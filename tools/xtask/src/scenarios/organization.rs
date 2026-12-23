// SPDX-License-Identifier: MPL-2.0

//! Exercise identities, grants, revocation and the terminal as members of an
//! organization.

use super::plugins::copy_tree;
use crate::image::Image;
use crate::interactive::tell_monitor;
use crate::scenarios::{AFTER_BOOT, ORGANIZATION_TIMEOUT, boot_machine_through, ready_over_apid};
use crate::terminal::{Organization, Tool};
use crate::{Result, ceremony, credentials, work};
use lab::{LABEL, has, value, wait_until};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{fs, thread};

/// Organization: what an organization does, through the cli binary alone,
/// in a directory of its own with its own home (so `~/.cli` is its
/// own): shows the ceremony, stamps the generic boot release, makes the
/// admin's credentials and a signer of config, installs a node, boots it;
/// then reads it, has an unsigned apply refused and a signed one taken,
/// fetches the recovery phrase once, finds nothing staged, stages the
/// release and upgrades to it, followed until slot B commits, revokes a
/// departed admin's credentials and signer (`cli organization revoke`), so
/// the API refuses the one and the node config the other signs, and shuts
/// the node down with the intent `cli intents install` keeps. Ready
/// needs the time from a public server: this one needs the network.
pub(super) fn organization_scenario(cli: &Path) -> Result {
    let dir = work().join("organization");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("home"))?;
    let ceremony = ceremony::dir();
    let ceremony = ceremony.to_str().ok_or("the ceremony's path isn't text")?;
    let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let tool = Tool {
        program: cli.to_owned(),
        home: dir.join("home"),
        endpoint: None,
        organization: Organization::Run,
    };
    tool.expect(&["organization", "ceremony", ceremony], true, "")?;
    let generic = Image::Boot.release(false);
    tool.expect(
        &[
            "release",
            "stamp",
            "--organization",
            ceremony,
            &generic.to_string_lossy(),
            &path("release.tar"),
        ],
        true,
        "",
    )?;
    tool.expect(
        &[
            "organization",
            "credentials",
            "--organization",
            ceremony,
            // Everything, and the recovery phrase, which only a
            // permission naming it reaches.
            "--permit",
            "all,r:trust.Recovery",
            "admin",
            &path("admin.pki"),
        ],
        true,
        "",
    )?;
    tool.expect(
        &[
            "organization",
            "signer",
            "--organization",
            ceremony,
            "maintainer",
            &path("maintainer.signer.pki"),
        ],
        true,
        "",
    )?;
    // A preset: the network's administrator, who may apply network config and
    // nothing else; and a permission that no longer exists, refused.
    tool.expect(
        &[
            "organization",
            "credentials",
            "--organization",
            ceremony,
            "--permit",
            "network",
            "netops",
            &path("netops.pki"),
        ],
        true,
        "",
    )?;
    tool.expect(
        &[
            "organization",
            "credentials",
            "--organization",
            ceremony,
            "--permit",
            "models",
            "nobody",
            &path("nobody.pki"),
        ],
        false,
        "models",
    )?;
    // One who may power the node and nothing else: no `read`.
    tool.expect(
        &[
            "organization",
            "credentials",
            "--organization",
            ceremony,
            "--permit",
            "x:node.Reboot,x:node.Shutdown",
            "unread",
            &path("unread.pki"),
        ],
        true,
        "",
    )?;
    // A second admin and a second signer, to revoke: each the
    // document `cli organization revoke` prints, to apply.
    tool.expect(
        &[
            "organization",
            "credentials",
            "--organization",
            ceremony,
            "--permit",
            "r",
            "departed",
            &path("departed.pki"),
        ],
        true,
        "",
    )?;
    tool.expect(
        &[
            "organization",
            "signer",
            "--organization",
            ceremony,
            "departed",
            &path("departed.signer.pki"),
        ],
        true,
        "",
    )?;
    for (file, revocation) in [
        ("departed.pki", "departed.revocation.yaml"),
        ("departed.signer.pki", "departed.signer.revocation.yaml"),
    ] {
        // The document alone, as a person saves it to apply.
        let printed = Command::new(cli)
            .args([
                "organization",
                "revoke",
                "--reason",
                "left the organization",
                &path(file),
            ])
            .env("HOME", &tool.home)
            .stdin(Stdio::null())
            .output()?;
        let document = String::from_utf8_lossy(&printed.stdout).into_owned();
        if !printed.status.success() || !document.contains("Revocation") {
            return Err(format!(
                concat!(
                    env!("CLI"),
                    " organization revoke {file} printed no revocation:\n{document}"
                ),
                document = document,
                file = file
            )
            .into());
        }
        fs::write(dir.join(revocation), document)?;
    }
    let disk = dir.join("node.img");
    tool.expect(
        &[
            "node",
            "install",
            "--organization",
            ceremony,
            // Its first config, cli's default, signed by the
            // organization's signer, as every node starts.
            "--signer",
            &path("maintainer.signer.pki"),
            &path("release.tar"),
            &disk.to_string_lossy(),
        ],
        true,
        "",
    )?;
    // Config of a namespace the node starts without, so applying it
    // changes nothing else.
    fs::write(
        dir.join("time.yaml"),
        "api:\n  namespace: time\n  kind: Sync\n  version: v1\n  facet: configuration\nspec:\n  servers:\n    - time.cloudflare.com\n",
    )?;

    let (done, outcome) = mpsc::channel();
    let mut started = None;
    let booted = boot_machine_through(&disk, ORGANIZATION_TIMEOUT, |_, port| {
        if started.is_none() {
            started = Some(port);
            let done = done.clone();
            let tool = Tool {
                endpoint: Some((format!("127.0.0.1:{port}"), path("admin.pki"))),
                ..tool.clone()
            };
            let signer = path("maintainer.signer.pki");
            let release = path("release.tar");
            let time = path("time.yaml");
            let netops = Tool {
                endpoint: Some((format!("127.0.0.1:{port}"), path("netops.pki"))),
                ..tool.clone()
            };
            let unread = Tool {
                endpoint: Some((format!("127.0.0.1:{port}"), path("unread.pki"))),
                ..tool.clone()
            };
            let departed = Departed {
                tool: Tool {
                    endpoint: Some((format!("127.0.0.1:{port}"), path("departed.pki"))),
                    ..tool.clone()
                },
                signer: path("departed.signer.pki"),
                revocations: [
                    path("departed.revocation.yaml"),
                    path("departed.signer.revocation.yaml"),
                ],
            };
            let disk = disk.clone();
            let ceremony = ceremony.to_owned();
            thread::spawn(move || {
                let _ = done.send(
                    operate(&tool, &netops, &unread, port, &signer, &release, &time)
                        .and_then(|()| node_shell(&tool, &signer))
                        .and_then(|()| access_cli(&tool, &ceremony, port))
                        .and_then(|()| frozen_console(&tool, &disk))
                        .and_then(|()| revoke(&tool, &departed, &signer, &time))
                        .and_then(|()| sealed_organization(&tool, port))
                        .and_then(|()| rotate_admin(&tool, port))
                        .and_then(|rotated| {
                            rotate_recovery(&rotated, port)?;
                            rotated.expect(&["apply", "shutdown"], true, "")
                        }),
                );
            });
        }
        Ok(())
    });
    match (outcome.recv_timeout(Duration::from_secs(15)), booted) {
        (Ok(Ok(())), Ok(_)) => {}
        (Ok(Err(err)), _) => return Err(err.into()),
        (_, Err(err)) => return Err(err),
        (Err(_), Ok(_)) => {
            return Err(
                concat!("the machine powered off before ", env!("CLI"), " was done").into(),
            );
        }
    }
    // With the node down, verify can't get a quote, and says so; with
    // the credentials the rotation gave.
    if let Some(port) = started {
        let rotated = dir.join(concat!(
            "home/.",
            env!("CLI"),
            "/organizations/run/admin.pki"
        ));
        let tool = Tool {
            endpoint: Some((
                format!("127.0.0.1:{port}"),
                rotated.to_string_lossy().into_owned(),
            )),
            ..tool
        };
        tool.expect(&["verify"], false, "quote")?;
    }
    println!(
        "xtask: through cli alone, stamped, installed and booted a node, read it, had \
         unsigned config refused and signed config taken, fetched the recovery phrase once, \
         verified it, staged and upgraded to a release, which committed, verified it again, \
         revoked a departed admin's credentials and signer, which were then refused, \
         shut it down by intent, and found nothing to verify once it was down"
    );
    Ok(())
}

/// The network preset's holder, through `netops`: refused time config,
/// naming the scope it would need, and refused a reboot, lacking power.
fn netops_refused(netops: &Tool, signer: &str, time: &str) -> std::result::Result<(), String> {
    netops.expect(&["apply", "--signer", signer, time], false, "needs ")?;
    // An intent it can't run isn't there, to it.
    netops.expect(
        &["apply", "reboot"],
        false,
        "node has no kind Reboot version v1",
    )
}

/// The administrator's steps on the running node, through `tool`.
fn operate(
    tool: &Tool,
    netops: &Tool,
    unread: &Tool,
    port: u16,
    signer: &str,
    release: &str,
    time: &str,
) -> std::result::Result<(), String> {
    ready_over_apid(port)?;
    tool.expect(&["get", "network.Link.v1.configuration"], true, "eth0")?;
    tool.expect(
        &["get", "network/network.Link.v1.configuration"],
        false,
        "a type names its namespace itself",
    )?;
    tool.expect(&["apply", time], false, "sign it with --signer")?;
    tool.expect(&["apply", "--signer", signer, time], true, "")?;
    read_logs(tool, unread, signer, time)?;
    reapply_as_read(tool, signer, time)?;
    send_envelopes(tool, signer)?;
    use_console(tool)?;
    tool.expect(
        &["apply", "--signer", signer, "--based-on", "nosuch", time],
        false,
        "based-on needs one record, <type>/<id>: nosuch",
    )?;
    tool.expect(
        &[
            "apply",
            "--signer",
            signer,
            "--based-on",
            "fixture.Report.v1.state/nosuch",
            time,
        ],
        false,
        "based-on needs a persistent proposal: fixture.Report.v1.state/nosuch",
    )?;
    tool.expect(&["fetch", "trust.Recovery.v1.secret"], true, "phrase")?;
    let again = tool.run(&["fetch", "trust.Recovery.v1.secret"])?;
    if again.1.contains("phrase:") {
        return Err(format!(
            "the recovery phrase could be fetched twice: {}",
            again.1
        ));
    }
    // verify, the user's gate: every line passes, the history to its
    // newest change.
    tool.expect(&["verify"], true, "every change to #")?;
    tool.expect(&["upgrade"], false, "nothing is staged")?;
    tool.expect(&["stage", release], true, "staged sha256:")?;
    tool.expect(&["upgrade"], true, "slot B committed")?;
    tool.expect(&["verify"], true, "every change to #")?;
    tool.expect(&["intents", "install"], true, "")?;
    netops_refused(netops, signer, time)
}

/// The upgrade answered done on slot B, as one who may read upgrades but
/// not the slots and tries they name is served it over the API: without
/// its `slot` and `try`, the fields marked as naming those, where the
/// admin, who reads everything, sees its slot.
pub(super) fn upgrades_hide_what_their_reader_cant_read(
    admin: &mut store::client::Client,
    port: u16,
) -> Result {
    let upgrades = store::Collection::new("boot", "boot.Upgrade.v1.result");
    let deadline = Instant::now() + Duration::from_secs(60);
    let done = loop {
        let records = admin.list(&upgrades).map_err(|err| err.to_string())?;
        if let Some(done) = records.iter().find(|record| {
            let spec = String::from_utf8_lossy(&record.spec);
            has(&spec, "phase", "done") && has(&spec, "slot", "B")
        }) {
            break done.key.clone();
        }
        if Instant::now() > deadline {
            return Err("no upgrade answered done on slot B".into());
        }
        thread::sleep(Duration::from_secs(1));
    };
    let credentials = credentials::client("upgrades", &["r:boot.Upgrade"], "access-ca")
        .map_err(|err| err.to_string())?;
    let mut reader = store::client::Client::connect_tls(
        &format!("127.0.0.1:{port}"),
        &credentials,
        Some(AFTER_BOOT),
    )?;
    let seen = reader
        .get(&done)
        .map_err(|err| err.to_string())?
        .ok_or("a reader of upgrades wasn't served the done one")?;
    let spec = String::from_utf8_lossy(&seen.spec);
    if !has(&spec, "phase", "done") {
        return Err(format!("a reader of upgrades was served: {spec}").into());
    }
    if value(&spec, "slot").is_some() || value(&spec, "try").is_some() {
        return Err(format!(
            "a reader who may not read slots or tries was served an upgrade's: {spec}"
        )
        .into());
    }
    Ok(())
}

/// Envelopes, as an organization keeps them in cli's home: one for
/// every member, written out signed with --output and sending nothing,
/// then applied, which the node reached takes; and one whose audience the
/// node isn't in, refused before anything is sent.
fn send_envelopes(tool: &Tool, signer: &str) -> std::result::Result<(), String> {
    let envelopes = tool.home.join(concat!(".", env!("CLI"), "/envelopes"));
    fs::create_dir_all(&envelopes).map_err(|err| err.to_string())?;
    let envelope = |audience: &str| {
        format!(
            "audience:\n{audience}documents:\n  - api:\n      namespace: time\n      kind: Sync\n      version: v1\n      facet: configuration\n    spec:\n      servers:\n        - time.google.com\n"
        )
    };
    fs::write(
        envelopes.join("timeservers.yaml"),
        envelope("  members: all\n"),
    )
    .map_err(|err| err.to_string())?;
    fs::write(
        envelopes.join("elsewhere.yaml"),
        envelope("  members: all\n  where:\n    board: spark\n"),
    )
    .map_err(|err| err.to_string())?;
    let written = envelopes.join("timeservers.signed");
    tool.expect(
        &[
            "apply",
            "timeservers",
            "--signer",
            signer,
            "--yes",
            "--output",
            &written.to_string_lossy(),
        ],
        true,
        "and written to",
    )?;
    let kept = fs::read_to_string(&written).map_err(|err| err.to_string())?;
    if !kept.contains("signature: ") || !kept.contains("certificate: ") {
        return Err(format!("the written envelope isn't signed:\n{kept}"));
    }
    tool.expect(
        &["apply", "timeservers", "--signer", signer, "--yes"],
        true,
        "applied time.Sync.v1.configuration",
    )?;
    tool.expect(
        &["get", "-o", "yaml", "time.Sync.v1.configuration"],
        true,
        "time.google.com",
    )?;
    tool.expect(
        &["apply", "elsewhere", "--signer", signer, "--yes"],
        false,
        "isn't in the audience",
    )
}

/// What `cli get -o yaml` prints is documents to apply: the network's
/// links, read so and applied back, are taken, and change nothing, so
/// the history gains no change.
fn reapply_as_read(tool: &Tool, signer: &str, time: &str) -> std::result::Result<(), String> {
    let (read, documents) = tool.run(&["get", "-o", "yaml", "network.Link.v1.configuration"])?;
    if !read || !documents.contains("kind: Link") {
        return Err(format!(
            concat!(
                env!("CLI"),
                " get -o yaml printed no Link documents:\n{documents}"
            ),
            documents = documents
        ));
    }
    let file = Path::new(time).with_file_name("links-as-read.yaml");
    fs::write(&file, &documents).map_err(|err| err.to_string())?;
    let changes = |tool: &Tool| -> std::result::Result<usize, String> {
        let (_, listed) = tool.run(&["get", "history.Change.v1.state"])?;
        Ok(listed.lines().count())
    };
    let before = changes(tool)?;
    tool.expect(
        &["apply", "--signer", signer, &file.to_string_lossy()],
        true,
        "",
    )?;
    if changes(tool)? != before {
        return Err(concat!(
            "applying the links as ",
            env!("CLI"),
            " get printed them changed the config"
        )
        .into());
    }
    Ok(())
}

/// `cli logs`, as a person reads a node's: every program's lines
/// merged, never going back in time; the kernel's last five; a program
/// the node has no lines from refused, saying so; a pipe closed early, as
/// `| head` does, ending it quietly; and following, a new line after an
/// apply, until interrupted, when it ends cleanly.
fn read_logs(
    tool: &Tool,
    unread: &Tool,
    signer: &str,
    time: &str,
) -> std::result::Result<(), String> {
    // Logs need `read`: credentials without it are refused.
    unread.expect(&["logs", "-n", "1"], false, "needs r")?;
    let (ok, all) = tool.run(&["logs", "-n", "200"])?;
    let lines: Vec<&str> = all.lines().filter(|l| !l.trim().is_empty()).collect();
    let times: Vec<f64> = lines
        .iter()
        .filter_map(|l| l.split_whitespace().next()?.parse().ok())
        .collect();
    let programs: std::collections::BTreeSet<&str> = lines
        .iter()
        .filter_map(|l| l.split_whitespace().nth(1))
        .collect();
    if !ok || times.len() != lines.len() || programs.len() < 3 {
        return Err(format!(
            concat!(
                env!("CLI"),
                " logs didn't merge every program's lines: {all}"
            ),
            all = all
        ));
    }
    if !times.windows(2).all(|pair| pair[0] <= pair[1]) {
        return Err(format!(
            concat!(env!("CLI"), " logs went back in time: {all}"),
            all = all
        ));
    }
    let (ok, kernel) = tool.run(&["logs", "dmesg", "-n", "5"])?;
    if !ok || kernel.lines().count() != 5 {
        return Err(format!(
            concat!(
                env!("CLI"),
                " logs dmesg -n 5 didn't give five lines: {kernel}"
            ),
            kernel = kernel
        ));
    }
    tool.expect(
        &["logs", "nosuch"],
        false,
        "the node has kept no lines from nosuch",
    )?;
    let mut piped = tool.command(&["logs"])?;
    piped.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = piped
        .spawn()
        .map_err(|err| format!(concat!("running ", env!("CLI"), " logs: {err}"), err = err))?;
    // Read one line, then close the pipe, as `head -1` does.
    {
        let mut out = std::io::BufReader::new(child.stdout.take().ok_or("no stdout")?);
        let mut first = String::new();
        std::io::BufRead::read_line(&mut out, &mut first).map_err(|err| err.to_string())?;
    }
    let status = child.wait().map_err(|err| err.to_string())?;
    if !status.success() {
        return Err(format!(
            concat!(env!("CLI"), " logs | head -1 ended {status}"),
            status = status
        ));
    }
    let mut following = tool.command(&["logs", "-f", "-n", "1"])?;
    following.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = following.spawn().map_err(|err| {
        format!(
            concat!("running ", env!("CLI"), " logs -f: {err}"),
            err = err
        )
    })?;
    let (lines, heard) = mpsc::channel();
    let out = child.stdout.take().ok_or("no stdout")?;
    thread::spawn(move || {
        for line in std::io::BufRead::lines(std::io::BufReader::new(out)).map_while(|l| l.ok()) {
            if lines.send(line).is_err() {
                return;
            }
        }
    });
    // The last line kept, then quiet; then the apply's.
    let _ = heard.recv_timeout(Duration::from_secs(10));
    while heard.recv_timeout(Duration::from_secs(1)).is_ok() {}
    // A change, so the node has something to say.
    let other = Path::new(time).with_file_name("time-pool.yaml");
    fs::write(
        &other,
        "api:\n  namespace: time\n  kind: Sync\n  version: v1\n  facet: configuration\nspec:\n  servers:\n    - pool.ntp.org\n",
    )
    .map_err(|err| err.to_string())?;
    tool.expect(
        &["apply", "--signer", signer, &other.to_string_lossy()],
        true,
        "",
    )?;
    let followed = heard.recv_timeout(Duration::from_secs(30)).is_ok();
    let _ = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status();
    let status = wait_for_exit(
        &mut child,
        concat!(env!("CLI"), " logs -f did not exit on SIGINT"),
    )?;
    if !followed {
        return Err(concat!(env!("CLI"), " logs -f printed nothing new after an apply").into());
    }
    // Interrupted, it ends by the signal or exits 0 or 130: never an error
    // of its own.
    if !status.success()
        && status.code() != Some(130)
        && std::os::unix::process::ExitStatusExt::signal(&status) != Some(2)
    {
        return Err(format!(
            concat!(env!("CLI"), " logs -f ended {status} when interrupted"),
            status = status
        ));
    }
    Ok(())
}

/// A child that never handles a signal must fail its own check before
/// the machine's deadline. Reap the child even on a timeout.
fn wait_for_exit(
    child: &mut std::process::Child,
    failure: &str,
) -> std::result::Result<std::process::ExitStatus, String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait().map_err(|err| err.to_string())? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            child.kill().map_err(|err| format!("{failure}: {err}"))?;
            child.wait().map_err(|err| format!("{failure}: {err}"))?;
            return Err(failure.to_owned());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// `cli console`, as a person uses it, in a terminal of its own (a
/// pseudo-terminal, which `script` makes, 100 by 30): it opens on Node,
/// connected, saying whether the node is ready; 2 to 6 show its
/// hardware, its records, its agents, its logs and the kernel's; q quits,
/// giving the terminal back.
/// Named a namespace, it opens on Records there.
fn use_console(tool: &Tool) -> std::result::Result<(), String> {
    // The tabs are the ones its foot names, "1 Node 2 …", whatever they
    // are; each is pressed in turn.
    let first = console_screens(tool, &[], &[], None)?;
    let tabs = tabs_named(first.first().map(String::as_str).unwrap_or_default());
    if tabs.len() < 2 || tabs[0] != "Node" {
        return Err(format!(
            concat!(env!("CLI"), " console's foot named no tabs: {tabs:?}"),
            tabs = tabs
        ));
    }
    let keys: Vec<String> = (2..=tabs.len()).map(|n| n.to_string()).collect();
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let screen = console_screens(tool, &[], &keys, None)?;
    // A frame for each: Node's says ready, Records' lists network; Logs'
    // and Kernel's are full of lines; any other names its tab.
    let lines = |frame: &str| frame.lines().filter(|l| !l.trim().is_empty()).count();
    for (tab, frame) in tabs.iter().zip(&screen) {
        let shown = match tab.as_str() {
            "Node" => frame.contains("ready"),
            "Records" => frame.contains("network"),
            "Logs" | "Kernel" => lines(frame) >= 10,
            _ => true,
        };
        if !frame.contains(tab.as_str()) || !shown {
            return Err(format!(
                concat!(env!("CLI"), " console's {tab} tab showed:\n{frame}"),
                frame = frame,
                tab = tab
            ));
        }
    }
    let screen = console_screens(tool, &["network"], &[], None)?;
    if !screen.iter().any(|frame| frame.contains("Link")) {
        return Err(concat!(
            env!("CLI"),
            " console network didn't open on network's records"
        )
        .into());
    }
    Ok(())
}

/// The tabs a console's foot names, in order: "1 Node 2 Hardware …".
pub(super) fn tabs_named(frame: &str) -> Vec<String> {
    let words: Vec<&str> = frame.split_whitespace().collect();
    let mut tabs = Vec::new();
    for pair in words.windows(2) {
        if pair[0] == (tabs.len() + 1).to_string()
            && pair[1].chars().next().is_some_and(char::is_uppercase)
        {
            tabs.push(pair[1].to_owned());
        }
    }
    tabs
}

/// Runs `cli console` with `place` in a pseudo-terminal, waits until
/// it's connected, sends each of `keys` in turn, a frame apart, then q,
/// and returns what it drew, its color codes taken out, a frame each key.
/// A key `monitor:<command>` tells `disk`'s machine that instead, and
/// `expect:<text>` waits for the console to draw it.
pub(super) fn console_screens(
    tool: &Tool,
    place: &[&str],
    keys: &[&str],
    disk: Option<&Path>,
) -> std::result::Result<Vec<String>, String> {
    let args: Vec<&str> = ["console"].iter().chain(place).copied().collect();
    let inner = tool.command(&args)?;
    let mut command = Command::new("script");
    command
        .args([
            "-q",
            "/dev/null",
            "sh",
            "-c",
            "stty rows 30 cols 320; exec \"$0\" \"$@\"",
        ])
        .arg(inner.get_program())
        .args(inner.get_args())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (key, value) in inner.get_envs() {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    if let Some(dir) = inner.get_current_dir() {
        command.current_dir(dir);
    }
    let mut child = command.spawn().map_err(|err| {
        format!(
            concat!("running ", env!("CLI"), " console: {err}"),
            err = err
        )
    })?;
    let mut input = child.stdin.take().ok_or("no stdin")?;
    let output = child.stdout.take().ok_or("no stdout")?;
    let drawn = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let reader = {
        let drawn = drawn.clone();
        thread::spawn(move || {
            let mut output = output;
            let mut buffer = [0u8; 4096];
            while let Ok(read) = std::io::Read::read(&mut output, &mut buffer) {
                if read == 0 {
                    break;
                }
                drawn.lock().unwrap().extend_from_slice(&buffer[..read]);
            }
        })
    };
    let text = || plain(&drawn.lock().unwrap());
    wait_until(
        concat!(env!("CLI"), " console to connect"),
        Duration::from_secs(30),
        || Ok(text().contains("connected")),
    )?;
    thread::sleep(Duration::from_secs(1));
    let mut frames = vec![text()];
    // Where what the last key or command did starts: an expected text may
    // be drawn while the step before it waits.
    let mut acted = drawn.lock().unwrap().len();
    for key in keys {
        let before = drawn.lock().unwrap().len();
        if let Some(command) = key.strip_prefix("monitor:") {
            // The machine itself, through QEMU's monitor.
            acted = before;
            let disk = disk.ok_or("no machine to tell")?;
            tell_monitor(disk, &[command]).map_err(|err| err.to_string())?;
        } else if let Some(text) = key.strip_prefix("expect:") {
            wait_until(
                &format!(concat!(env!("CLI"), " console to say {text}"), text = text),
                Duration::from_secs(60),
                || Ok(plain(&drawn.lock().unwrap()[acted..]).contains(text)),
            )?;
        } else {
            acted = before;
            std::io::Write::write_all(&mut input, key.as_bytes()).map_err(|err| err.to_string())?;
            thread::sleep(Duration::from_secs(2));
        }
        frames.push(plain(&drawn.lock().unwrap()[before..]));
    }
    std::io::Write::write_all(&mut input, b"q").map_err(|err| err.to_string())?;
    let status = wait_for_exit(
        &mut child,
        concat!(env!("CLI"), " console did not quit on q"),
    )?;
    drop(input);
    let _ = reader.join();
    if !status.success() {
        return Err(format!(
            concat!(env!("CLI"), " console ended {status} on q"),
            status = status
        ));
    }
    if !String::from_utf8_lossy(&drawn.lock().unwrap()).contains("\x1b[?1049l") {
        return Err(concat!(env!("CLI"), " console didn't leave its screen on quitting").into());
    }
    Ok(frames)
}

/// `cli console` on a node that freezes: QEMU stops the machine and
/// the console says it's lost; `c`, then Enter for the place it offers,
/// keeps what it last said in a capture, in the organization's
/// captures/, holding the records
/// `cli get` read; the machine goes on, and it's connected again.
fn frozen_console(tool: &Tool, disk: &Path) -> std::result::Result<(), String> {
    let (_, links) = tool.run(&["get", "network.Link.v1.state"])?;
    console_screens(
        tool,
        &[],
        &[
            "monitor:stop",
            "expect:lost",
            "c",
            "expect:capture to:",
            "\r",
            // "captured what it last said in <path>" while lost, or
            // "captured in <path>": either way, a capture was kept.
            "expect:captured ",
            "monitor:cont",
            "expect:connected",
        ],
        Some(disk),
    )?;
    let folder = tool
        .home
        .join(concat!(".", env!("CLI"), "/organizations/run/captures"));
    let capture = fs::read_dir(&folder)
        .map_err(|err| format!("{}: {err}", folder.display()))?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|e| e == "capture"))
        .ok_or_else(|| format!("no capture in {}", folder.display()))?;
    let held = fs::read_to_string(&capture).map_err(|err| err.to_string())?;
    for link in ["eth0", "lo"] {
        if links.contains(link) && !(held.contains("network.Link.v1.state") && held.contains(link))
        {
            return Err(format!(
                concat!("{} doesn't hold the link {link} ", env!("CLI"), " get read"),
                capture.display(),
                link = link
            ));
        }
    }
    Ok(())
}

/// Text a terminal draws, its escape sequences taken out.
pub(super) fn plain(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                // Parameters, then one final letter.
                while let Some(&next) = chars.peek() {
                    chars.next();
                    if next.is_ascii_alphabetic() || next == '~' {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// `cli organization rotate admin`, as an organization replaces its admin's
/// credentials: the organization's admin.pki is replaced, the node takes
/// the new and refuses the old. Returns cli with the new ones.
/// `cli shell`, in a terminal, as a person types it: the node's
/// records as folders (`ls /`, `cd`, `cat`, `tree`), a line's output to a
/// program here or a file, `edit` in the person's editor, which applies
/// the edited config signed, and `run`, an intent with its fields.
fn node_shell(tool: &Tool, signer: &str) -> std::result::Result<(), String> {
    let dir = tool.home.join("shell");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let file = |name: &str| dir.join(name).to_string_lossy().into_owned();
    // The editor: adds a second time server after the first.
    let editor = file("editor");
    fs::write(
        &editor,
        "#!/bin/sh\nexec perl -0pi -e 's/(\\n(\\s*)- [^\\n]+)/$1\\n$2- time.google.com/' \"$1\"\n",
    )
    .map_err(|err| err.to_string())?;
    fs::set_permissions(&editor, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .map_err(|err| err.to_string())?;
    let command = tool.command(&["shell", "--signer", signer])?;
    let quote = |text: &std::ffi::OsStr| format!("'{}'", text.to_string_lossy());
    let script = std::iter::once(quote(command.get_program()))
        .chain(command.get_args().map(quote))
        .collect::<Vec<_>>()
        .join(" ")
        + "; echo SHELL-DONE";
    let env: Vec<(String, String)> = command
        .get_envs()
        .filter_map(|(name, value)| {
            Some((
                name.to_string_lossy().into_owned(),
                value?.to_string_lossy().into_owned(),
            ))
        })
        .chain([
            ("EDITOR".to_owned(), editor.clone()),
            ("VISUAL".to_owned(), editor.clone()),
        ])
        .collect();
    let env: Vec<(&str, &str)> = env.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
    // In a terminal, as a person types it: the prompt, a line, its output.
    let said = terminal_session(
        &script,
        &env,
        &[
            (":/ $ ", &|_| "ls /".to_owned()),
            ("history", &|_| "exit".to_owned()),
            ("SHELL-DONE", &|_| String::new()),
        ],
    )?;
    if !said.contains("@") || !said.contains("time") {
        return Err(format!(
            concat!(env!("CLI"), " shell in a terminal showed:\n{said}"),
            said = said
        ));
    }
    // Then each command, piped, a line at a time until the input ends: the
    // same lines, with no prompt to wait on.
    let lines = [
        format!("ls / > {}", file("root.txt")),
        format!("ls -l /history > {}", file("history.txt")),
        format!("ls /history/Object.v1.state > {}", file("objects.txt")),
        "cd network/Link.v1.state".to_owned(),
        format!("cat eth0 > {}", file("eth0.txt")),
        format!("ls | grep eth > {}", file("eth.txt")),
        format!("tree /time > {}", file("tree.txt")),
        "cd /time/Sync.v1.configuration".to_owned(),
        "edit default".to_owned(),
        "cd /network".to_owned(),
        "run Reset link=eth0".to_owned(),
    ];
    let mut piped = tool.command(&["shell", "--signer", signer])?;
    let mut child = piped
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            format!(
                concat!("running ", env!("CLI"), " shell piped: {err}"),
                err = err
            )
        })?;
    if let Some(mut input) = child.stdin.take() {
        std::io::Write::write_all(&mut input, (lines.join("\n") + "\n").as_bytes())
            .map_err(|err| err.to_string())?;
    }
    let output = child.wait_with_output().map_err(|err| err.to_string())?;
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    for line in said.lines() {
        println!("[{}] shell: {line}", LABEL.get());
    }
    if !output.status.success() {
        return Err(format!(
            concat!(env!("CLI"), " shell, piped, {}:\n{said}"),
            output.status,
            said = said
        ));
    }
    let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap_or_default();
    for (what, text, wanted) in [
        ("ls /", read("root.txt"), "network"),
        ("ls /", read("root.txt"), "time"),
        ("cat eth0", read("eth0.txt"), "eth0"),
        ("ls | grep eth", read("eth.txt"), "eth0"),
        ("tree /time", read("tree.txt"), "Sync.v1.configuration"),
    ] {
        if !text.contains(wanted) {
            return Err(format!(
                "the shell's {what} didn't show {wanted:?}: {text:?}\n{said}"
            ));
        }
    }
    // A long folder is listed a page at a time, saying how many more there
    // are, and ls -l counts them all.
    let history = read("history.txt");
    let count: usize = history
        .lines()
        .find(|line| line.split_whitespace().next() == Some("Object.v1.state"))
        .and_then(|line| line.split_whitespace().last()?.parse().ok())
        .ok_or_else(|| format!("ls -l /history has no count for Object.v1.state: {history:?}"))?;
    let objects = read("objects.txt");
    let listed = objects
        .lines()
        .filter(|line| !line.starts_with('…'))
        .count();
    let more = objects.lines().last().and_then(|line| {
        line.strip_prefix("… ")?
            .strip_suffix(" more")?
            .parse::<usize>()
            .ok()
    });
    println!(
        "[{}] xtask: the shell lists {listed} of {count} history objects, then {more:?} more",
        LABEL.get()
    );
    let paged = match more {
        Some(more) => listed + more == count && count > listed,
        None => listed == count,
    };
    if !paged || (count > 200 && more.is_none()) {
        return Err(format!(
            "ls /history/Object.v1.state listed {listed} and said {more:?} more, of {count}"
        ));
    }
    if read("eth.txt").lines().any(|line| !line.contains("eth")) {
        return Err(format!("ls | grep eth let through {:?}", read("eth.txt")));
    }
    // The edit was applied, signed: the node's config has the server.
    let (_, config) = tool.run(&["get", "-o", "yaml", "time.Sync.v1.configuration"])?;
    if !config.contains("time.google.com") {
        return Err(format!(
            "the shell's edit wasn't applied: time.Sync.v1.configuration is {config:?}\n{said}"
        ));
    }
    // The run was: the node answers the reset, on record as the admin's.
    let (_, resets) = tool.run(&["get", "network.Reset.v1.result"])?;
    if !resets.contains("requester: admin") {
        return Err(format!(
            "the shell's run Reset link=eth0 has no answer: {resets:?}\n{said}"
        ));
    }
    Ok(())
}

/// The access model as cli shows it: `get network` as one holding
/// only r:network gives each kind's MODE, what its class allows, and YOU,
/// what they may; `get network -o tree` as the admin names the logins the
/// node has seen; an apply as r:network is refused in one line, naming
/// the letter it needs and what's held; and a signer reaching only
/// w:network can't sign its own revocation, so rotating it alone is
/// refused, before anything changes; with `--revoke-with` a signer that
/// may, it rotates, and the new one still reaches only w:network.
fn access_cli(tool: &Tool, ceremony: &str, port: u16) -> std::result::Result<(), String> {
    let dir = tool.home.join("access");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let file = |name: &str| dir.join(name).to_string_lossy().into_owned();
    tool.expect(
        &[
            "organization",
            "credentials",
            "--organization",
            ceremony,
            "--permit",
            "r:network",
            "netreader",
            &file("netreader.pki"),
        ],
        true,
        "",
    )?;
    let reader = Tool {
        endpoint: Some((format!("127.0.0.1:{port}"), file("netreader.pki"))),
        ..tool.clone()
    };
    let (ok, table) = reader.run(&["get", "network"])?;
    let configuration = "network.Link.v1.configuration";
    let short = host::address::unversioned(configuration);
    let link = table.lines().find(|line| {
        line.split_whitespace()
            .next()
            .is_some_and(|kind| kind == configuration || kind == short)
    });
    let shown = link.is_some_and(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        words.get(2) == Some(&"rw") && words.get(3) == Some(&"r")
    });
    if !ok || !table.contains("MODE") || !table.contains("YOU") || !shown {
        return Err(format!(
            "get network as r:network didn't show Link's MODE rw and YOU r:\n{table}"
        ));
    }
    let (ok, tree) = tool.run(&["get", "network", "-o", "tree"])?;
    if !ok || !tree.contains("admin") || !tree.contains("netreader") {
        return Err(format!(
            "get network -o tree as the admin didn't name the logins it has seen:\n{tree}"
        ));
    }
    let route = file("route.yaml");
    fs::write(
        &route,
        "api:\n  namespace: network\n  kind: Route\n  version: v1\n  facet: configuration\nspec:\n  name: documentation\n  to: 198.51.100.0/24\n  via: 10.0.2.2\n",
    )
    .map_err(|err| err.to_string())?;
    reader.expect(
        &["apply", &route],
        false,
        "refused: network.Route.v1.configuration needs w. Your credentials hold r:network.",
    )?;
    // A signer of the organization's own, reaching only network: rotating
    // it sends its revocation, trust config it may not sign, so the
    // rotation is refused before anything changes.
    let home = dir.join("home");
    let signing = Tool {
        home: home.clone(),
        ..tool.clone()
    };
    let organization = home.join(concat!(".", env!("CLI"), "/organizations/run"));
    signing.expect(
        &["organization", "signer", "--permit", "w:network", "admin"],
        true,
        "",
    )?;
    let (_, credentials) = tool.endpoint.clone().ok_or("no node")?;
    fs::copy(&credentials, organization.join("admin.pki")).map_err(|err| err.to_string())?;
    let held = |path: &Path| -> std::result::Result<Vec<String>, String> {
        let text = fs::read(path).map_err(|err| format!("{}: {err}", path.display()))?;
        let signer = pki::Credentials::decode(&text).ok_or("the signer doesn't decode")?;
        let der = release::der(&signer.certificate).ok_or("the signer's certificate isn't PEM")?;
        Ok(pki::permissions(&der))
    };
    let kept = organization.join("admin.signer.pki");
    let before = fs::read(&kept).map_err(|err| err.to_string())?;
    if held(&kept)? != ["w:network"] {
        return Err(format!(
            "a signer made for w:network holds {:?}",
            held(&kept)?
        ));
    }
    let (rotated, said) = signing.run(&[
        "organization",
        "rotate",
        "signer",
        "--node",
        &format!("127.0.0.1:{port}"),
        "--yes",
    ])?;
    if rotated
        || !said.contains("needs a signer with w:trust")
        || fs::read(&kept).map_err(|err| err.to_string())? != before
    {
        return Err(format!(
            "rotating a w:network signer alone wasn't refused before anything changed: {said:?}"
        ));
    }
    let trustee = file("trustee.signer.pki");
    signing.expect(
        &[
            "organization",
            "signer",
            "--permit",
            "w:trust",
            "trustee",
            &trustee,
        ],
        true,
        "",
    )?;
    signing.expect(
        &[
            "organization",
            "rotate",
            "signer",
            "--node",
            &format!("127.0.0.1:{port}"),
            "--revoke-with",
            &trustee,
            "--yes",
        ],
        true,
        "",
    )?;
    if fs::read(&kept).map_err(|err| err.to_string())? == before {
        return Err(concat!(
            env!("CLI"),
            " organization rotate signer --revoke-with didn't replace the signer"
        )
        .into());
    }
    let after = held(&kept)?;
    if after != ["w:network"] {
        return Err(format!(
            "the rotated signer holds {after:?}, where the one it replaced held w:network"
        ));
    }
    Ok(())
}

fn rotate_admin(tool: &Tool, port: u16) -> std::result::Result<Tool, String> {
    let (_, old) = tool.endpoint.clone().ok_or("no node to rotate on")?;
    let kept = tool
        .home
        .join(concat!(".", env!("CLI"), "/organizations/run/admin.pki"));
    fs::copy(&old, &kept).map_err(|err| format!("{}: {err}", kept.display()))?;
    let before = fs::read(&kept).map_err(|err| err.to_string())?;
    let address = format!("127.0.0.1:{port}");
    // Rotating revokes the old credentials, which a signer signs: the
    // organization's own, made as a person makes it.
    if !tool
        .home
        .join(concat!(
            ".",
            env!("CLI"),
            "/organizations/run/admin.signer.pki"
        ))
        .exists()
    {
        tool.expect(&["organization", "signer", "admin"], true, "")?;
    }
    tool.expect(
        &[
            "organization",
            "rotate",
            "admin",
            "--node",
            &address,
            "--yes",
        ],
        true,
        "",
    )?;
    if fs::read(&kept).map_err(|err| err.to_string())? == before {
        return Err(concat!(
            env!("CLI"),
            " organization rotate admin didn't replace admin.pki"
        )
        .into());
    }
    let with = |credentials: &Path| Tool {
        endpoint: Some((address.clone(), credentials.to_string_lossy().into_owned())),
        ..tool.clone()
    };
    let rotated = with(&kept);
    rotated.expect(&["get", "network.Link.v1.configuration"], true, "eth0")?;
    with(Path::new(&old)).expect(&["get", "network.Link.v1.configuration"], false, "")?;
    Ok(rotated)
}

/// `cli organization rotate recovery`: the node makes a new phrase, which
/// cli takes and keeps in the organization, where `cli
/// organization secrets` shows it.
fn rotate_recovery(tool: &Tool, port: u16) -> std::result::Result<(), String> {
    let address = format!("127.0.0.1:{port}");
    tool.expect(
        &[
            "organization",
            "rotate",
            "recovery",
            "--node",
            &address,
            "--yes",
        ],
        true,
        "nodes have the new recovery, and refuse the old",
    )?;
    let (shown, secrets) = tool.run(&["organization", "secrets"])?;
    if !shown
        || !secrets.contains("trust.Recovery.v1.secret/default")
        || !secrets.contains("phrase:")
    {
        return Err(format!(
            concat!(
                env!("CLI"),
                " organization secrets didn't show the new phrase:\n{secrets}"
            ),
            secrets = secrets
        ));
    }
    Ok(())
}

/// A sealed organization, as a person keeps one: a copy of the run's
/// organization, real files in a home of its own, sealed with a
/// passphrase; unlocked, cli reaches the node with the credentials
/// sealed in it; locked, it can't; the recovery key, shown once, unlocks
/// it too. The passphrase is typed at a terminal, so it runs in one.
fn sealed_organization(tool: &Tool, port: u16) -> std::result::Result<(), String> {
    // A short path: the holder's socket lives in the organization's folder,
    // and macOS takes Unix socket paths of 104 bytes at most.
    let home = work().join("seal");
    let _ = fs::remove_dir_all(&home);
    let organization = home.join(concat!(".", env!("CLI"), "/organizations/s"));
    for part in ["public", "private"] {
        copy_tree(&ceremony::dir().join(part), &organization.join(part))
            .map_err(|err| err.to_string())?;
    }
    let (_, credentials) = tool.endpoint.clone().ok_or("no node")?;
    fs::copy(&credentials, organization.join("admin.pki")).map_err(|err| err.to_string())?;
    let cli = tool.program.to_string_lossy().into_owned();
    let get = format!("'{cli}' get --node 127.0.0.1:{port} network.Link.v1.configuration");
    let script = format!(
        "'{cli}' organization seal && '{cli}' unlock && {get} && '{cli}' lock; \
         {get}; '{cli}' unlock && {get} && '{cli}' lock; echo SESSION-DONE"
    );
    const PASSPHRASE: &str = "correct horse battery staple twice";
    let recovery = |said: &str| {
        said.lines()
            .map(str::trim)
            .find(|l| l.len() == 39 && l.matches('-').count() == 7)
            .unwrap_or_default()
            .to_owned()
    };
    let said = terminal_session(
        &script,
        &[
            (
                &host::variable("HOME"),
                home.join(concat!(".", env!("CLI")))
                    .to_string_lossy()
                    .as_ref(),
            ),
            (&host::variable("ORGANIZATION"), "s"),
            ("HOME", home.to_string_lossy().as_ref()),
        ],
        &[
            ("A passphrase, to unlock it day to day: ", &|_| {
                PASSPHRASE.into()
            }),
            ("Again: ", &|_| PASSPHRASE.into()),
            ("Passphrase, or the recovery key: ", &|_| PASSPHRASE.into()),
            ("Passphrase, or the recovery key: ", &recovery),
            ("SESSION-DONE", &|_| String::new()),
        ],
    )?;
    for wanted in [
        "Sealed ",
        "Its recovery key, which also unlocks it:",
        concat!("is unlocked until ", env!("CLI"), " lock"),
        "eth0",
        "is locked.",
        concat!("is sealed and locked: ", env!("CLI"), " unlock opens it"),
    ] {
        if !said.contains(wanted) {
            return Err(format!(
                "the sealed organization never said {wanted:?}:\n{said}"
            ));
        }
    }
    if said
        .matches(concat!("is unlocked until ", env!("CLI"), " lock"))
        .count()
        != 2
    {
        return Err(format!(
            "the recovery key didn't unlock the organization:\n{said}"
        ));
    }
    let mut left: Vec<String> = fs::read_dir(&organization)
        .map_err(|err| err.to_string())?
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    left.sort();
    if left
        .iter()
        .any(|name| name == "private" || name == "admin.pki")
    {
        return Err(format!(
            "sealing left plain keys beside the sealed file: {left:?}"
        ));
    }
    Ok(())
}

/// A terminal session's step: what to wait for it to say, and what to
/// type then, made from all it has said.
type Step<'a> = (&'a str, &'a dyn Fn(&str) -> String);

/// Runs `script` under `sh` in a terminal of its own (a pseudo-terminal,
/// which `script` makes), with `env`; at each step, once the terminal has
/// said its text (each step waits past the one before), types what the
/// step makes of all it has said, and Enter. Returns all it said, its
/// escape codes taken out.
fn terminal_session(
    script: &str,
    env: &[(&str, &str)],
    steps: &[Step],
) -> std::result::Result<String, String> {
    let mut command = Command::new("script");
    command
        .args(["-q", "/dev/null", "sh", "-c", script])
        .envs(env.iter().copied())
        .env_remove(host::variable("SIGNER"))
        .env_remove(host::variable("CREDENTIALS"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|err| format!("running a terminal: {err}"))?;
    let mut input = child.stdin.take().ok_or("no stdin")?;
    let output = child.stdout.take().ok_or("no stdout")?;
    let said = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let reader = {
        let said = said.clone();
        thread::spawn(move || {
            let mut output = output;
            let mut buffer = [0u8; 4096];
            while let Ok(read) = std::io::Read::read(&mut output, &mut buffer) {
                if read == 0 {
                    break;
                }
                said.lock().unwrap().extend_from_slice(&buffer[..read]);
            }
        })
    };
    let text = || plain(&said.lock().unwrap());
    let mut from = 0;
    for (wait, answer) in steps {
        wait_until(
            &format!("the terminal to say {wait:?}"),
            Duration::from_secs(60),
            || Ok(text()[from..].contains(wait)),
        )?;
        let now = text();
        from = now[from..]
            .find(wait)
            .map_or(now.len(), |at| from + at + wait.len());
        let typed = answer(&now);
        if !typed.is_empty() {
            std::io::Write::write_all(&mut input, format!("{typed}\r").as_bytes())
                .map_err(|err| err.to_string())?;
        }
    }
    drop(input);
    let _ = child.wait();
    let _ = reader.join();
    let all = text();
    for line in all.lines() {
        println!("[{}] terminal: {line}", LABEL.get());
    }
    Ok(all)
}

/// Someone who left: their credentials and signer, and the revocation of
/// each, as `cli organization revoke` printed it.
struct Departed {
    tool: Tool,
    signer: String,
    revocations: [String; 2],
}

/// Revocation, through cli: the departed admin reads and their signer's
/// config is taken; once the organization's signer applies a revocation
/// of each, the API refuses their credentials, the node refuses config
/// their signer signed, and the administrator's own still work.
fn revoke(
    tool: &Tool,
    departed: &Departed,
    signer: &str,
    time: &str,
) -> std::result::Result<(), String> {
    departed
        .tool
        .expect(&["get", "network.Link.v1.configuration"], true, "eth0")?;
    tool.expect(&["apply", "--signer", &departed.signer, time], true, "")?;
    for revocation in &departed.revocations {
        tool.expect(&["apply", "--signer", signer, revocation], true, "")?;
    }
    departed
        .tool
        .expect(&["get", "network.Link.v1.configuration"], false, "")?;
    tool.expect(
        &["apply", "--signer", &departed.signer, time],
        false,
        "certificate is revoked",
    )?;
    tool.expect(
        &["get", "trust.Revocation.v1.configuration"],
        true,
        "departed",
    )?;
    tool.expect(&["apply", "--signer", signer, time], true, "")
}
