// SPDX-License-Identifier: MPL-2.0

//! Follow upgrades from a saved release and recovery after an unexpected
//! shutdown.

use super::history::{history_back, history_proven, newest_change};
use super::organization::console_screens;
use super::releases::Releases;
use crate::interactive::tell_monitor;
use crate::scenarios::{AFTER_BOOT, TRIAL_TIMEOUT, boot_machine, boot_machine_within, over_apid};
use crate::terminal::{Organization, Tool};
use crate::{Result, bench, credentials, exec, root, secureboot, work};
use lab::{LABEL, has, value, wait_until};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;
use std::{env, fs, thread};

/// The installed release saved by `make baseline` for upgrade tests.
fn baseline() -> PathBuf {
    root().join("target/baseline")
}

/// From the baseline: a node installed from the last release kept
/// (`make baseline`), as nodes in the field run it, is upgraded to this
/// tree's build, made for the same organization, and commits. A change of
/// format that strands nodes on older images (a manifest line the old
/// image can't read) fails here before it reaches a board.
pub(super) fn from_baseline(cli: &Path) -> Result {
    let kept = baseline();
    let ceremony = host::ceremony::Ceremony::new(kept.join("ceremony"));
    let old = kept.join("releases/boot/stamped.tar");
    if !ceremony.exists() || !old.exists() {
        return Err("there's no baseline to upgrade from: make baseline keeps one".into());
    }
    let dir = work().join("from-baseline");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    // This tree's build, for the baseline's organization, as its
    // release would be made.
    let build = dir.join("build");
    exec(
        Command::new(env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
            .current_dir(root())
            .args(["xtask", "kernel"])
            .env("XTASK_WORK", &build)
            .env("XTASK_CEREMONY", kept.join("ceremony")),
    )?;
    let new = build.join("releases/boot/stamped.tar");
    // The board procedure, then the same without its re-sign.
    // Both run, so one's failure doesn't hide what the other shows.
    let resigned = baseline_upgrade(cli, &ceremony, &old, &new, &dir.join("resigned"), true);
    let unsigned = baseline_upgrade(cli, &ceremony, &old, &new, &dir.join("unsigned"), false);
    let failed: Vec<String> = [("re-signed", resigned), ("not re-signed", unsigned)]
        .into_iter()
        .filter_map(|(how, result)| result.err().map(|err| format!("{how}: {err}")))
        .collect();
    if !failed.is_empty() {
        return Err(failed.join("; ").into());
    }
    println!(
        "xtask: a node of the baseline release, its config re-signed by a signer this tree \
         issued, took this tree's build with its old credentials, committed, and loaded its \
         config; the new credentials work there and the old are refused. Without the re-sign, \
         it came up with no config, saying why"
    );
    Ok(())
}

/// One node of the baseline release, as the organization's boards are:
/// installed with its old signer's config, reached with its old
/// credentials (`target/baseline/admin.pki`, `admin.signer.pki`). With
/// `resign`, its config is signed again, while it runs the old release,
/// by a signer this tree's cli issues (`--permit w`); then today's
/// cli upgrades it with the old credentials. After slot B commits,
/// credentials this tree issues work, the old are refused, and the config
/// is loaded; without the re-sign, no config is applied and the node
/// says why.
fn baseline_upgrade(
    cli: &Path,
    ceremony: &host::ceremony::Ceremony,
    old: &Path,
    new: &Path,
    dir: &Path,
    resign: bool,
) -> Result {
    fs::create_dir_all(dir)?;
    let new = new.to_owned();
    let label = if resign {
        "from-baseline"
    } else {
        "from-baseline-unsigned"
    };
    let kept = baseline();
    let decode = |name: &str| -> Result<pki::Credentials> {
        let path = kept.join(name);
        pki::Credentials::decode(
            &fs::read(&path).map_err(|err| format!("{}: {err}", path.display()))?,
        )
        .ok_or_else(|| format!("{} doesn't decode", path.display()).into())
    };
    let old_admin = decode("admin.pki")?;
    let admin = credentials::issue(
        &ceremony.dir,
        "credentials",
        "admin",
        &credentials::ADMIN,
        &dir.join("current.pki"),
    )?;
    let disk = dir.join("node.img");
    bench::install(
        &ceremony.dir,
        &kept.join("admin.signer.pki"),
        old,
        &disk,
        1 << 30,
    )?;
    // The machine is the baseline organization's: its firmware has that
    // ceremony's keys, as setup mode would load them from the disk's
    // enroll folder.
    let _ = fs::remove_file(disk.with_extension("vars"));
    secureboot::enroll_from(&disk.with_extension("vars"), ceremony)?;
    LABEL.set(label);
    // Today's cli with the old credentials, and a signer it issues for
    // the organization, as the procedure makes one.
    let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
    fs::write(dir.join("old-admin.pki"), old_admin.encode())?;
    let ceremony_dir = kept.join("ceremony").to_string_lossy().into_owned();
    let tool = |port: u16| Tool {
        program: cli.to_owned(),
        home: dir.join("home"),
        endpoint: Some((format!("127.0.0.1:{port}"), path("old-admin.pki"))),
        organization: Organization::Given,
    };
    fs::create_dir_all(dir.join("home"))?;
    if resign {
        tool(0).expect(
            &[
                "organization",
                "signer",
                "--organization",
                &ceremony_dir,
                "--permit",
                "w",
                "resigner",
                &path("resigner.signer.pki"),
            ],
            true,
            "",
        )?;
    }
    // On the old release: the config signed again, then the upgrade sent,
    // with the old credentials.
    let (sent, upgraded) = mpsc::channel();
    let mut upgrade_sent = false;
    let mut started = false;
    boot_machine_within(&disk, TRIAL_TIMEOUT, |_, port| {
        if !started {
            started = true;
            let (sent, old_admin, new) = (sent.clone(), old_admin.clone(), new.clone());
            let tool = tool(port);
            let resigner = path("resigner.signer.pki");
            thread::spawn(move || {
                let result = (|| -> std::result::Result<(), String> {
                    let _connected = store::client::Client::connect_tls(
                        &format!("127.0.0.1:{port}"),
                        &old_admin,
                        Some(TRIAL_TIMEOUT),
                    )
                    .map_err(|err| format!("the old credentials on the old node: {err}"))?;
                    if resign {
                        let (applied, said) =
                            tool.run(&["config", "sign", "--all", "--signer", &resigner, "--yes"])?;
                        if !applied {
                            return Err(format!(
                                "re-signing the old node's config with a signer this tree \
                                 issued: {said:?}"
                            ));
                        }
                    }
                    bench::sent(tool.command(&["upgrade", &new.to_string_lossy()])?)
                })();
                let _ = sent.send(result);
            });
        }
        // What went wrong before the upgrade was sent ends the boot now,
        // said, instead of as a machine that never restarted.
        match upgraded.try_recv() {
            Ok(Err(err)) => Err(format!("before the upgrade, on the baseline node: {err}").into()),
            Ok(Ok(())) => {
                upgrade_sent = true;
                Ok(())
            }
            Err(_) => Ok(()),
        }
    })?;
    if !upgrade_sent {
        match upgraded.recv_timeout(Duration::from_secs(15)) {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                return Err(format!("the baseline node refused this tree's release: {err}").into());
            }
            Err(_) => {
                return Err("the baseline node restarted before the upgrade was sent".into());
            }
        }
    }
    // The new release, on trial in slot B, commits; then the credentials
    // and the config are as the procedure leaves them.
    let (done, committed) = mpsc::channel();
    let mut started = false;
    let mut checked = false;
    boot_machine_within(&disk, TRIAL_TIMEOUT, |_, port| {
        if !started {
            started = true;
            let (done, admin, old_admin) = (done.clone(), admin.clone(), old_admin.clone());
            thread::spawn(move || {
                let result = (|| -> std::result::Result<(), String> {
                    let mut client = store::client::Client::connect_tls(
                        &format!("127.0.0.1:{port}"),
                        &admin,
                        Some(TRIAL_TIMEOUT),
                    )
                    .map_err(|err| {
                        format!("this tree's credentials on the upgraded node: {err}")
                    })?;
                    let slot = store::Key::new("boot", "boot.Slot.v1.state", "B");
                    wait_until("slot B to commit", TRIAL_TIMEOUT, || {
                        Ok(client
                            .get(&slot)
                            .map_err(|err| err.to_string())?
                            .is_some_and(|r| {
                                has(String::from_utf8_lossy(&r.spec), "committed", "true")
                            }))
                    })?;
                    let links = client
                        .list(&store::Collection::new("network", "network.Link.v1.state"))
                        .map_err(|err| format!("this tree's credentials, upgraded: {err}"))?;
                    if links.is_empty() {
                        return Err("this tree's credentials read no links once upgraded".into());
                    }
                    let refused = store::client::Client::connect_tls(
                        &format!("127.0.0.1:{port}"),
                        &old_admin,
                        Some(Duration::from_secs(10)),
                    )
                    .and_then(|mut old| {
                        old.list(&store::Collection::new("network", "network.Link.v1.state"))
                            .map_err(std::io::Error::other)
                    });
                    let mut found = Vec::new();
                    if refused.as_ref().is_ok_and(|links| !links.is_empty()) {
                        found.push("the old credentials still read the upgraded node".to_owned());
                    }
                    let saved = client
                        .get(&store::Key::new(
                            "config",
                            "config.Saved.v1.state",
                            "default",
                        ))
                        .map_err(|err| err.to_string())?
                        .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
                        .unwrap_or_default();
                    let loaded = has(&saved, "loaded", "true");
                    let why = value(&saved, "why").is_some();
                    if resign && !loaded {
                        found.push(format!(
                            "the re-signed config didn't load after the upgrade: {saved:?}"
                        ));
                    }
                    if !resign && (loaded || !why) {
                        found.push(format!(
                            "config its old signer signed was taken after the upgrade, or no \
                             reason was given: {saved:?}"
                        ));
                    }
                    if resign && let Err(err) = old_client(port) {
                        found.push(err);
                    }
                    client.shutdown().map_err(|err| err.to_string())?;
                    if found.is_empty() {
                        Ok(())
                    } else {
                        Err(found.join("; "))
                    }
                })();
                let _ = done.send(result);
            });
        }
        // A check that failed ends the boot now, said.
        match committed.try_recv() {
            Ok(Err(err)) => Err(format!("after the upgrade ({label}): {err}").into()),
            Ok(Ok(())) => {
                checked = true;
                Ok(())
            }
            Err(_) => Ok(()),
        }
    })?;
    if checked {
        return Ok(());
    }
    match committed.recv_timeout(Duration::from_secs(15)) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(format!("after the upgrade ({label}): {err}").into()),
        Err(_) => Err(format!("{label}: the upgraded node stopped before slot B committed").into()),
    }
}

/// The baseline's own cli, which `make baseline` keeps beside it,
/// against the node at `port`, now of this tree's build: its list reads
/// the node's records (never silently none), and its console, which
/// follows the store's watch, shows the node ready. A person who hasn't
/// updated cli yet still reaches a node that has moved on.
fn old_client(port: u16) -> std::result::Result<(), String> {
    let program = baseline().join(concat!(env!("CLI")));
    if !program.exists() {
        println!(
            concat!(
                "[{}] xtask: the baseline keeps no ",
                env!("CLI"),
                " of its own, so an old client isn't tried"
            ),
            LABEL.get()
        );
        return Ok(());
    }
    let dir = work().join("from-baseline/old-client");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let ceremony = host::ceremony::Ceremony::new(baseline().join("ceremony"));
    let credentials = dir.join("admin.pki");
    credentials::issue(
        &ceremony.dir,
        "credentials",
        "admin",
        &credentials::ADMIN,
        &credentials,
    )
    .map_err(|err| err.to_string())?;
    let old = Tool {
        program,
        home: dir.clone(),
        endpoint: Some((
            format!("127.0.0.1:{port}"),
            credentials.to_string_lossy().into_owned(),
        )),
        organization: Organization::Given,
    };
    let (ok, links) = old.run(&["get", "network.Link.v1.state"])?;
    if !ok || !links.contains("eth0") {
        return Err(format!(
            concat!(
                "the baseline's ",
                env!("CLI"),
                " listed no links on this tree's node: {links:?}"
            ),
            links = links
        ));
    }
    // A known break of this cut, pinned so a change is seen: an apply
    // names its parent by the config's SHA-256, where the baseline's
    // cli sends the config's text, so the node refuses its every
    // apply as made against an older config. Upgrading cli is the way
    // on; when this passes, the break is gone and this check goes.
    let signer = dir.join("signer.pki");
    credentials::issue(&ceremony.dir, "signer", "old-client", &["w"], &signer)
        .map_err(|err| err.to_string())?;
    let time = dir.join("time.yaml");
    fs::write(
        &time,
        "api:\n  namespace: time\n  kind: Sync\n  version: v1\n  facet: configuration\nspec:\n  servers:\n    - time.google.com\n",
    )
    .map_err(|err| err.to_string())?;
    let (applied, said) = old.run(&[
        "apply",
        "--signer",
        &signer.to_string_lossy(),
        &time.to_string_lossy(),
    ])?;
    if applied || !said.contains("made against an older config") {
        return Err(format!(
            "expected for this cut: the baseline's cli apply refused as made against an \
             older config; it {} and said {said:?}",
            if applied { "applied" } else { "failed" }
        ));
    }
    println!(
        "[{}] xtask: expected for this cut: the baseline's cli apply was refused as made \
         against an older config",
        LABEL.get()
    );
    let screens = console_screens(&old, &[], &[], None)?;
    if !screens.first().is_some_and(|frame| frame.contains("ready")) {
        return Err(format!(
            concat!(
                "the baseline's ",
                env!("CLI"),
                " console never showed this tree's node ready: {screens:?}"
            ),
            screens = screens
        ));
    }
    Ok(())
}

/// Unclean shutdown: the node checkpoints its history as it boots; two
/// changes after it, then the power is cut, QEMU killed with no shutdown.
/// The next boot says so: the anchor reads shutdown=unclean, and lost and
/// set-aside name the same count, at least those two (the node may record
/// more of its own before the cut), which are the changes set aside; the
/// config in force is
/// whole, and the TPM's index is the replay of the changes kept. After a
/// clean reboot it reads shutdown=orderly and lost=0.
pub(super) fn unclean_shutdown(disk: &Path) -> Result {
    let anchor = store::Key::new("history", "history.Anchor.v1.state", "default");
    let read = |client: &mut store::client::Client, key: &store::Key| {
        client
            .get(key)
            .ok()
            .flatten()
            .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
            .unwrap_or_default()
    };
    let time = |server: &str| {
        format!(
            "api:\n  namespace: time\n  kind: Sync\n  version: v1\n  facet: configuration\nspec:\n  servers:\n    - {server}\n"
        )
    };
    // Two changes after the boot's checkpoint, then the power goes.
    let mut cut = false;
    boot_machine(disk, |line, port| {
        if cut || !line.starts_with("reboot: the hostname is") {
            return Ok(());
        }
        cut = true;
        let mut client = over_apid(port, Some(AFTER_BOOT))?;
        history_back(&mut client)?;
        let before = newest_change(&mut client)?;
        for server in ["time.google.com", "pool.ntp.org"] {
            match client.apply(&time(server)) {
                Ok((true, _)) => {}
                other => return Err(format!("applying a change got {other:?}").into()),
            }
        }
        // Both recorded as changes before the power goes.
        wait_until("both changes on record", Duration::from_secs(30), || {
            Ok(newest_change(&mut client)? >= before + 2)
        })?;
        tell_monitor(disk, &["quit"])?;
        Ok(())
    })?;
    // The boot after: what was lost is said, set aside, and proven around.
    let mut checked = None;
    boot_machine(disk, |line, port| {
        if checked.is_some() || !line.starts_with("reboot: the hostname is") {
            return Ok(());
        }
        let mut client = over_apid(port, Some(AFTER_BOOT))?;
        // The node publishes the history's changes before its anchor, so
        // once the anchor is there, every change it speaks for is listed.
        let _ = wait_until("the history's anchor", Duration::from_secs(30), || {
            Ok(!read(&mut client, &anchor).is_empty())
        });
        let said = read(&mut client, &anchor);
        let count = |field: &str| value(&said, field).and_then(|n| n.parse::<usize>().ok());
        let result = (|| -> std::result::Result<(), String> {
            let lost = count("lost");
            if !has(&said, "shutdown", "unclean")
                || lost.is_none_or(|lost| lost < 2)
                || count("set-aside") != lost
                || value(&said, "proven").is_none()
            {
                return Err(format!("after the power cut the anchor says {said:?}"));
            }
            let lost = lost.unwrap_or_default();
            let changes = client
                .list(&store::Collection::new(
                    "history",
                    "history.Change.v1.state",
                ))
                .map_err(|err| err.to_string())?;
            let aside = changes
                .iter()
                .filter(|c| lab::has(String::from_utf8_lossy(&c.spec), "set-aside", "yes"))
                .count();
            if aside != lost {
                let listed: String = changes
                    .iter()
                    .map(|c| format!("{}:\n{}\n", c.key.id, String::from_utf8_lossy(&c.spec)))
                    .collect();
                // What Node needs to tell why: the anchor, read again
                // after the list, and config's whole journal of this boot.
                let anchor_now = client
                    .get(&anchor)
                    .map_err(|err| err.to_string())?
                    .map(|r| String::from_utf8_lossy(&r.spec).into_owned());
                let journal: String = client
                    .logs(Some("config"), 10_000)
                    .map_err(|err| err.to_string())?
                    .iter()
                    .map(|entry| format!("{:>10.6}  {}\n", entry.time.as_secs_f64(), entry.text))
                    .collect();
                return Err(format!(
                    "{aside} changes are set aside, where the anchor says {lost}; the changes \
                     listed ({}):\n{listed}the anchor after the list: {anchor_now:?}\nconfig's \
                     journal:\n{journal}",
                    changes.len()
                ));
            }
            let network = client
                .config(Some("network"))
                .map_err(|err| err.to_string())?;
            if !network.contains("kind: Link") {
                return Err(format!("the config in force isn't whole: {network}"));
            }
            history_proven(&mut client)?;
            badge(port, "changes set aside after an unclean shutdown")?;
            badge(port, ", its checkpoint at change ")
        })();
        checked = Some(result);
        client.reboot()?;
        Ok(())
    })?;
    match checked {
        Some(result) => result?,
        None => return Err("the node never came back after the power cut".into()),
    }
    // A clean reboot: nothing lost. What was set aside stays set aside,
    // and said so, until a person approves it.
    let mut clean = None;
    boot_machine(disk, |line, port| {
        if clean.is_some() || !line.starts_with("reboot: the hostname is") {
            return Ok(());
        }
        let mut client = over_apid(port, Some(AFTER_BOOT))?;
        clean = Some(read(&mut client, &anchor));
        badge(port, "certified by its TPM")?;
        tell_monitor(disk, &["quit"])?;
        Ok(())
    })?;
    let clean = clean.unwrap_or_default();
    if !has(&clean, "shutdown", "orderly") || !has(&clean, "lost", "0") {
        return Err(format!("after a clean reboot the anchor says {clean:?}").into());
    }
    println!(
        "xtask: after a power cut the node said which changes were lost and set them aside, \
         its config whole and its history proven without them; after a clean reboot, nothing lost"
    );
    Ok(())
}

/// What cli's trust badge says of the node at `port`, in its console:
/// it must say `wanted`.
fn badge(port: u16, wanted: &str) -> std::result::Result<(), String> {
    let tool = Tool {
        program: bench::cli()?,
        home: work().join("badge-home"),
        endpoint: Some((
            format!("127.0.0.1:{port}"),
            credentials::admin_path().to_string_lossy().into_owned(),
        )),
        organization: Organization::Run,
    };
    fs::create_dir_all(&tool.home).map_err(|err| err.to_string())?;
    let screens = console_screens(&tool, &[], &[], None)?;
    if !screens.iter().any(|frame| frame.contains(wanted)) {
        return Err(format!(
            concat!(env!("CLI"), "'s trust badge never said {wanted:?}:\n{}"),
            screens.join("\n"),
            wanted = wanted
        ));
    }
    Ok(())
}

/// Access (the access model's tests for CI): permissions are letters and
/// a reach, and the store checks every call against the type it touches,
/// whose class says what it allows. Over the API, every type the node
/// publishes, walked with no permissions, with `r:network` and with bare
/// `r`: each read is allowed or refused as the rule says. A list or watch
/// across namespaces returns nothing the caller may not read. A refusal
/// is kept as one record, its count raised by the next. A certificate with
/// an old word is refused, naming it. Credentials used once are on record
/// as a login, and once revoked, the login says so and they're refused.
pub(super) fn access(disk: &Path, releases: &Releases) -> Result {
    let cli = releases.cli.clone();
    let mut checked = None;
    boot_machine(disk, |line, port| {
        if checked.is_some() || !line.starts_with("reboot: the hostname is") {
            return Ok(());
        }
        checked = Some(access_checks(port, &cli));
        tell_monitor(disk, &["quit"])?;
        Ok(())
    })?;
    match checked {
        Some(result) => result.map_err(Into::into),
        None => Err("the node never came up".into()),
    }
}

fn access_checks(port: u16, cli: &Path) -> std::result::Result<(), String> {
    let address = format!("127.0.0.1:{port}");
    let mut admin = over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string())?;
    let mut watch = over_apid(port, Some(AFTER_BOOT))
        .map_err(|err| err.to_string())?
        .watch_all()
        .map_err(|err| err.to_string())?;
    let records = match watch.next_event().map_err(|err| err.to_string())? {
        store::Event::Snapshot(records) => records,
        other => return Err(format!("the whole-store watch began with {other:?}")),
    };
    // Each type, and its class, from the schema the node publishes for it.
    let mut classes: std::collections::BTreeMap<(String, String), String> = Default::default();
    for record in &records {
        if let Some(r#type) = record.key.r#type.strip_suffix(".schema") {
            let spec = String::from_utf8_lossy(&record.spec);
            if let Some(class) = spec.lines().find_map(|l| l.strip_prefix("class: ")) {
                classes.insert(
                    (record.key.namespace.clone(), r#type.to_owned()),
                    class.trim().to_owned(),
                );
            }
        }
    }
    if classes.len() < 10 {
        return Err(format!("only {} types publish a class", classes.len()));
    }
    let connect =
        |name: &str, permissions: &[&str]| -> std::result::Result<store::client::Client, String> {
            let credentials = credentials::client(name, permissions, "access-ca")
                .map_err(|err| format!("issuing {permissions:?}: {err}"))?;
            store::client::Client::connect_tls(&address, &credentials, Some(AFTER_BOOT))
                .map_err(|err| err.to_string())
        };
    // The walk: every type, three sets of credentials, the rule's answer.
    type Rule = fn(&str, &str) -> bool;
    let walks: [(&str, &[&str], Rule); 3] = [
        ("access-none", &[], |_, _| false),
        ("access-network", &["r:network"], |namespace, class| {
            namespace == "network" && class != "secret"
        }),
        ("access-reader", &["r"], |_, class| class != "secret"),
    ];
    for (name, permissions, may) in walks {
        let mut client = connect(name, permissions)?;
        for ((namespace, r#type), class) in &classes {
            let got = client.list(&store::Collection::new(namespace, r#type));
            let allowed = may(namespace, class);
            // Allowed reads answer; refused ones give nothing, an error or,
            // as a type the caller may not read is to it, no records.
            let gave = got.as_ref().is_ok_and(|records| !records.is_empty());
            if (allowed && got.is_err()) || (!allowed && gave) {
                return Err(format!(
                    "{permissions:?} reading {type} ({class}): {got:?}, where the rule says {}",
                    if allowed { "allowed" } else { "refused" }
                ));
            }
        }
        // Across namespaces, a watch returns only what it may read.
        if let Ok(mut watch) = client.watch_all()
            && let Ok(store::Event::Snapshot(seen)) = watch.next_event()
        {
            {
                for record in seen {
                    let class = classes
                        .get(&(record.key.namespace.clone(), record.key.r#type.clone()))
                        .cloned()
                        .unwrap_or_default();
                    if !record.key.r#type.ends_with(".schema")
                        && !may(&record.key.namespace, &class)
                    {
                        return Err(format!("{permissions:?}'s watch returned {}", record.key));
                    }
                }
            }
        }
    }
    // A refusal is one record, its count raised by the next.
    let refusals = || -> std::result::Result<Vec<String>, String> {
        let mut admin = over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string())?;
        Ok(classes
            .keys()
            .filter(|(_, t)| t.contains("Refusal"))
            .flat_map(|(n, t)| {
                admin
                    .list(&store::Collection::new(n, t))
                    .unwrap_or_default()
            })
            .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
            .collect())
    };
    let mut network = connect("access-refused", &["r:network"])?;
    let _ = network.list(&store::Collection::new("time", "time.Sync.v1.state"));
    let once = refusals()?;
    let _ = network.list(&store::Collection::new("time", "time.Sync.v1.state"));
    let twice = refusals()?;
    if once.is_empty() || twice.len() != once.len() || twice == once {
        return Err(format!(
            "refusals weren't kept as one record counted again: {once:?} then {twice:?}"
        ));
    }
    // An old word is refused, by name.
    match connect("access-old", &["read"]).and_then(|mut c| {
        c.list(&store::Collection::new("network", "network.Link.v1.state"))
            .map_err(|err| err.to_string())
    }) {
        Err(err) if err.contains("read") => {}
        other => {
            return Err(format!(
                "a certificate with the old word read got {other:?}"
            ));
        }
    }
    // A login, then its revocation.
    let departed = work().join("access-departed.pki");
    let credentials = credentials::client("access-departed", &["r"], "access-ca")
        .map_err(|err| err.to_string())?;
    fs::write(&departed, credentials.encode()).map_err(|err| err.to_string())?;
    let mut client = store::client::Client::connect_tls(&address, &credentials, Some(AFTER_BOOT))
        .map_err(|err| err.to_string())?;
    client
        .list(&store::Collection::new("network", "network.Link.v1.state"))
        .map_err(|err| format!("a reader's first read: {err}"))?;
    let logins = |admin: &mut store::client::Client| -> Vec<String> {
        classes
            .keys()
            .filter(|(_, t)| t.contains("Login"))
            .flat_map(|(n, t)| {
                admin
                    .list(&store::Collection::new(n, t))
                    .unwrap_or_default()
            })
            .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
            .filter(|spec| spec.contains("access-departed"))
            .collect()
    };
    if logins(&mut admin).is_empty() {
        return Err("a first use of credentials left no login on record".into());
    }
    let revocation = Command::new(cli)
        .args(["organization", "revoke", "--reason", "left"])
        .arg(&departed)
        .output()
        .map_err(|err| err.to_string())?;
    match admin.apply(&String::from_utf8_lossy(&revocation.stdout)) {
        Ok((true, _)) => {}
        other => return Err(format!("revoking a login got {other:?}")),
    }
    let revoked = logins(&mut admin);
    if !revoked
        .iter()
        .any(|spec| has(spec, "revoked", "true") || spec.lines().any(|l| l == "revoked: true"))
    {
        return Err(format!("the revoked login doesn't say so: {revoked:?}"));
    }
    if store::client::Client::connect_tls(&address, &credentials, Some(Duration::from_secs(10)))
        .ok()
        .and_then(|mut c| {
            c.list(&store::Collection::new("network", "network.Link.v1.state"))
                .ok()
        })
        .is_some()
    {
        return Err("revoked credentials still read".into());
    }
    Ok(())
}

/// Orderly twice: the same disk, no copy between, shut down over the API
/// and booted again; each boot's history anchor is printed, and the
/// second must say the shutdown before it was orderly.
pub(super) fn orderly_twice(disk: &Path) -> Result {
    let anchor = store::Key::new("history", "history.Anchor.v1.state", "default");
    let mut said = Vec::new();
    for boot in 0..2 {
        let mut seen = None;
        // The kernel plugin saying it took out the first boot's fault, which
        // the history put back.
        let mut taken_out = None;
        boot_machine(disk, |line, port| {
            if line.starts_with(BOOT_BEFORES_FAULT) && line.contains("isn't this boot's") {
                taken_out = Some(line.to_owned());
            }
            if seen.is_none() && line.starts_with("reboot: the hostname is") {
                let mut client = over_apid(port, Some(AFTER_BOOT))?;
                // The first boot's fault, the disk growing, was that boot's:
                // this one, whose disk doesn't grow, has none.
                if boot == 0 {
                    let said = boot_before_faults(&mut client)?;
                    println!("xtask: orderly-twice: {said}");
                }
                // The anchor is published once config has read the
                // history back, which may come after the hostname.
                let mut read = || {
                    client
                        .get(&anchor)
                        .ok()
                        .flatten()
                        .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
                        .unwrap_or_default()
                };
                let _ = wait_until("the history's anchor", Duration::from_secs(30), || {
                    Ok(!read().is_empty())
                });
                seen = Some(read());
                client.shutdown()?;
            }
            Ok(())
        })?;
        let seen = seen.unwrap_or_default();
        println!("xtask: orderly-twice: the anchor said {seen:?}");
        said.push(seen);
        if boot == 0 {
            let line = taken_out.ok_or(
                "the kernel plugin never said it took out the first boot's fault: the history didn't put it back, or nothing took it out",
            )?;
            println!(
                "xtask: orderly-twice: the history put the first boot's fault back, and the kernel plugin took it out: {line}"
            );
        }
    }
    if !has(&said[1], "shutdown", "orderly") {
        return Err(format!(
            "after a clean shutdown of the same disk, the anchor says {:?}",
            said[1]
        )
        .into());
    }
    Ok(())
}

/// What the kernel plugin says as it takes out a live fault of a boot
/// before, which the history put back: here, the first boot's.
const BOOT_BEFORES_FAULT: &str = "kernel: kernel.Fault.v1.telemetry/virtio_blk.";

/// The first boot's fault record (`faults_over_apid`) on a boot of a copy
/// of it, once the history's anchor is there (the history puts persisted
/// records back before it publishes the anchor, and the kernel plugin waits
/// on it too): gone, and no other, since this boot's disk doesn't grow.
/// That the history put it back and the plugin took it out is the plugin's
/// own line on the console (`BOOT_BEFORES_FAULT`); the history's published
/// changes name config documents only, not persisted records.
fn boot_before_faults(client: &mut store::client::Client) -> std::result::Result<String, String> {
    let anchor = store::Key::new("history", "history.Anchor.v1.state", "default");
    wait_until("the history's anchor", Duration::from_secs(60), || {
        Ok(client
            .get(&anchor)
            .map_err(|err| err.to_string())?
            .is_some())
    })?;
    let faults = store::Collection::new("kernel", "kernel.Fault.v1.telemetry");
    let mut listed = Vec::new();
    wait_until(
        "the first boot's fault taken out",
        Duration::from_secs(60),
        || {
            listed = client
                .list(&faults)
                .map_err(|err| format!("listing {faults}: {err}"))?;
            Ok(listed.is_empty())
        },
    )
    .map_err(|err| format!("{err}: {listed:?}"))?;
    Ok(
        "the history's anchor is there, and this boot, whose disk didn't grow, has no fault record"
            .to_owned(),
    )
}
