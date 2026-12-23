// SPDX-License-Identifier: MPL-2.0

//! Run a smoke boot and exercise installation from both the network and the
//! console.

use super::organization::{plain, tabs_named};
use super::records::check_definitions;
use crate::image::{Image, board, initramfs};
use crate::interactive::tell_monitor;
use crate::kernel::kernel;
use crate::scenarios::{
    AFTER_BOOT, TEST_DISK_SIZE, TRIAL_TIMEOUT, boot_machine_within, machines_lock, over_apid,
    ready_over_apid, test_disk,
};
use crate::terminal::{Organization, Tool};
use crate::{Result, bench, ceremony, shipping, version, work};
use lab::{LABEL, value};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;
use std::{env, fs, thread};

/// The smoke test: the try scenario alone, without the run's first boot:
/// the boot image built, stamped and installed on a new node, which comes
/// to ready, its API answering, having run only its release's programs.
/// In the run's work directory, one at a time with runs there.
pub(crate) fn smoke() -> Result {
    let _lock = machines_lock("a `cargo xtask run` is going; waiting for it to end")?;
    kernel(Image::Boot, &initramfs(Image::Boot)?)?;
    LABEL.set("smoke");
    try_scenario()?;
    println!("xtask: smoke test: passed");
    Ok(())
}

/// The smoke test of the developer's own recipe: a node `make org node`
/// made in an environment of its own, from nothing, booted headless, with
/// cli working for that environment's organization as make set it
/// (`CLI_HOME`, `CLI_ORGANIZATION`): its credentials, its signer
/// and the releases it stamped. It comes to ready, so it took its own signed first config;
/// it ran only its release's programs; a config signed with the recipe's
/// signer is taken through cli; `cli verify` passes; and it powers
/// off when asked.
pub(crate) fn smoke_installed(disk: &Path, release: &Path) -> Result {
    let named = work().join("releases").join(host::stamp::file_name(
        Image::Boot.board(),
        &version()?,
        None,
    ));
    shipping::verify(&named, release)?;
    let release = release.to_owned();
    let given = |name: &str| {
        env::var(name).map_err(|_| format!("{name} names make's environment: run make smoke-test"))
    };
    let organization = Path::new(&given(&host::variable("HOME"))?)
        .join("organizations")
        .join(given(&host::variable("ORGANIZATION"))?);
    let credentials = organization
        .join("admin.pki")
        .to_string_lossy()
        .into_owned();
    let tool = Tool {
        program: bench::cli()?,
        home: work().join("smoke-home"),
        endpoint: None,
        organization: Organization::Given,
    };
    fs::create_dir_all(&tool.home)?;
    let time = work().join("smoke-time.yaml");
    fs::write(
        &time,
        "api:\n  namespace: time\n  kind: Sync\n  version: v1\n  facet: configuration\nspec:\n  servers:\n    - time.cloudflare.com\n",
    )?;
    let time = time.to_string_lossy().into_owned();
    let (done, outcome) = mpsc::channel();
    let mut started = false;
    LABEL.set("smoke");
    let booted = boot_machine_within(disk, TRIAL_TIMEOUT, |_, port| {
        if !started {
            started = true;
            let done = done.clone();
            let tool = Tool {
                endpoint: Some((format!("127.0.0.1:{port}"), credentials.clone())),
                ..tool.clone()
            };
            let time = time.clone();
            let release = release.clone();
            thread::spawn(move || {
                let checked = (|| -> std::result::Result<(), String> {
                    ready_over_apid(port)?;
                    let mut client =
                        over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string())?;
                    runs_only_its_release(&mut client, &release)?;
                    check_definitions(&mut client)?;
                    // Each reading and its derived rate travel in a single
                    // observation. The first sample alone has no rate.
                    let link = store::Key::of("network.Link.v1.state", "eth0");
                    let deadline = std::time::Instant::now() + Duration::from_secs(15);
                    loop {
                        if let Some(snapshot) = client.get(&link).map_err(|e| e.to_string())? {
                            let observed = store::Read::of(&snapshot.spec);
                            if [
                                "rx_packets",
                                "tx_packets",
                                "rx_packets_per_second",
                                "tx_packets_per_second",
                            ]
                            .iter()
                            .all(|name| {
                                observed
                                    .get(name)
                                    .and_then(|s| s.parse::<u64>().ok())
                                    .is_some()
                            }) {
                                println!(
                                    "xtask: observed both link counts and their rates together"
                                );
                                break;
                            }
                        }
                        if std::time::Instant::now() >= deadline {
                            return Err("no complete link observation with rates".into());
                        }
                        thread::sleep(Duration::from_millis(200));
                    }
                    tool.expect(
                        &["get", "network.Link.v1.state", "-o", "schema"],
                        true,
                        "rate-of: rx_packets",
                    )?;
                    tool.expect(
                        &["get", "network.Link.v1", "-o", "reference"],
                        true,
                        "rx_packets",
                    )?;
                    tool.expect(
                        &["get", "network.Resolve.v1", "-o", "facets"],
                        true,
                        "network.Resolve.v1.result",
                    )?;
                    // It runs the release by the name it was built under.
                    let version = version()?;
                    let booted = client
                        .get(&store::Key::of("boot.Release.v1.state", "booted"))
                        .map_err(|err| err.to_string())?
                        .and_then(|record| value(String::from_utf8_lossy(&record.spec), "release"));
                    if booted.as_deref() != Some(&*version) {
                        return Err(format!(
                            "the node runs release {booted:?}, not {version:?}, the name it was built under"
                        ));
                    }
                    println!("xtask: the node runs release {version}, as built");
                    // Signed by the organization's signer, which cli
                    // finds itself, as it does for a person.
                    tool.expect(&["apply", &time], true, "")?;
                    super::records::check_navigation(&mut client)?;
                    // A successful library call cannot tell us whether the
                    // installed command reaches that same reader. Follow
                    // the node's own evidence through the public interface.
                    let system = "node.System.v1.state/init";
                    let program = "node.Program.v1.state/init";
                    for (step, subject, expected) in [
                        ("get", program, "node.Program.v1.state/init"),
                        ("describe", system, "node.System.v1.state.schema"),
                        ("members", system, program),
                        ("links", system, program),
                        ("references", program, system),
                        ("why", "network/resolvable", "network.Lookup.v1.telemetry/*"),
                        (
                            "history",
                            "document:time.Sync.v1.configuration",
                            "history.Change.v1.state/",
                        ),
                    ] {
                        tool.expect(&["navigate", step, subject], true, expected)?;
                    }
                    tool.expect(&["verify"], true, "")?;
                    client
                        .shutdown()
                        .map_err(|err| format!("shutting down over api: {err}"))
                })();
                let _ = done.send(checked);
            });
        }
        Ok(())
    });
    match (outcome.recv_timeout(Duration::from_secs(15)), booted) {
        (Ok(Ok(())), Ok(_)) => {}
        (Ok(Err(err)), _) => return Err(err.into()),
        (_, Err(err)) => return Err(err),
        (Err(_), Ok(_)) => return Err("the machine powered off before the checks were done".into()),
    }
    println!(
        "xtask: smoke test: passed: the node `make node` made came to ready on its own signed \
         first config, ran only its release's programs, took a signed apply and verified"
    );
    Ok(())
}

/// Try: the image people run (`make boot`, `cargo xtask try`), with no
/// test programs, on a new node `cli node install` made, comes to
/// `node/ready` with the API answering, and powers off when the host asks.
/// Ready needs the time synchronized, from a public server: this one needs
/// the network.
pub(super) fn try_scenario() -> Result {
    let disk = test_disk(&work().join("try-scenario-disk.img"), Image::Boot)?;
    let (ready, outcome) = mpsc::channel();
    let mut polling = false;
    let booted = boot_machine_within(&disk, TRIAL_TIMEOUT, |_, port| {
        if !polling {
            polling = true;
            let ready = ready.clone();
            thread::spawn(move || {
                let _ = ready.send(ready_then_shut_down(port, false));
            });
        }
        Ok(())
    });
    // What the host saw over the API says more than the machine's end.
    match (outcome.recv_timeout(Duration::from_secs(15)), booted) {
        (Ok(Ok(())), Ok(console)) => {
            // Its foot names the tabs.
            // Its foot names its tabs, whatever they are, Node first.
            let named = console
                .iter()
                .map(|line| tabs_named(&plain(line.as_bytes())))
                .max_by_key(Vec::len)
                .unwrap_or_default();
            if named.first().map(String::as_str) != Some("Node") || named.len() < 3 {
                return Err(format!("the console's foot named no tabs: {named:?}").into());
            }
        }
        (Ok(Err(err)), _) => return Err(err.into()),
        (_, Err(err)) => return Err(err),
        (Err(_), Ok(console)) => {
            return Err(format!(
                "the machine powered off before the host saw it ready, after {} lines",
                console.len()
            )
            .into());
        }
    }
    println!("xtask: the boot image came to node/ready on a new node and powered off when asked");
    Ok(())
}

/// install-mode: the boot image on a disk laid out for its board and
/// nothing else, no identity and no first config, as a machine that
/// booted from the network has none: the config program says why no
/// config is applied, the network brings eth0 up on DHCP by itself, and
/// the console says the node waits to be installed, with the command at
/// QEMU's leased address, the code of api's temporary certificate and the
/// disk by its udev name. Then, as a person would: cli's install over
/// the network is refused when the code isn't approved, sending nothing;
/// any other call is refused; and with the console's code approved, the
/// node checks it, writes its own disk and reboots. That disk then boots
/// as a node: ready, its API answering the admin's credentials, running
/// only its release's programs.
pub(super) fn install_mode_scenario() -> Result {
    let path = work().join("install-mode-disk.img");
    let disk = test_disk(&path, Image::Boot)?;
    install_blank(&disk)?;
    ready_boot(&disk, false)?;
    println!(
        "xtask: a node with no config waits to be installed, at its leased address, shows its code, refuses an unapproved install and every other call, takes one approved, writes its own disk, and boots from it to ready"
    );
    Ok(())
}

fn install_blank(disk: &Path) -> Result {
    let tar = fs::read(Image::Boot.release(true))?;
    let release = release::layout::Release::read(&tar, attest::sha256)?;
    let (_, board) = board(Image::Boot.board())?;
    layout::write(disk, TEST_DISK_SIZE, &board.layout, &release.boot)?;
    install_from_console(disk, "the state partition holds no saved config", false)
}

/// Change only the disk. The firmware variables and TPM, including the
/// checkpoint written by the running installation, belong to the machine.
pub(super) fn reinstall_tpm() -> Result {
    let disk = test_disk(&work().join("reinstall-tpm.img"), Image::Boot)?;
    ready_boot(&disk, false)?;
    fs::rename(&disk, disk.with_extension("previous"))?;
    install_blank(&disk)?;
    ready_boot(&disk, true)?;
    ready_boot(&disk, false)?;
    // Swap only the system disk, twice. Rejection needs positive evidence
    // from config. A guest that merely fails to boot is a failed test.
    fs::rename(&disk, disk.with_extension("current"))?;
    fs::rename(disk.with_extension("previous"), &disk)?;
    rejects_previous_disk(&disk)?;
    fs::rename(&disk, disk.with_extension("previous"))?;
    fs::rename(disk.with_extension("current"), &disk)?;
    ready_boot(&disk, false)?;
    println!(
        "xtask: the same TPM admitted the reinstall, rejected the prior disk and still admitted the current disk"
    );
    Ok(())
}

fn rejects_previous_disk(disk: &Path) -> Result {
    let (done, outcome) = mpsc::channel();
    let mut probe = Some((done, disk.to_owned()));
    boot_machine_within(disk, TRIAL_TIMEOUT, |_, port| {
        if let Some((done, disk)) = probe.take() {
            thread::spawn(move || {
                let start = std::time::Instant::now();
                let refused = loop {
                    if start.elapsed() >= AFTER_BOOT {
                        break Err(
                            "no explicit checkpoint refusal from the previous disk".to_string()
                        );
                    }
                    if let Ok(mut client) = over_apid(port, Some(Duration::from_secs(5)))
                        && let Ok(log) = client.logs(Some("config"), 1000)
                        && log.iter().any(|entry| {
                            entry
                                .text
                                .contains("the TPM checkpoint does not match the retained history")
                        })
                    {
                        let anchor = store::Key::only("history.Anchor.v1.state");
                        break match client.get(&anchor) {
                            Ok(None) => Ok(()),
                            Ok(Some(_)) => Err("the previous disk published an anchor".into()),
                            Err(err) => Err(err.to_string()),
                        };
                    }
                    thread::sleep(Duration::from_millis(250));
                };
                let _ = done.send(refused);
                let _ = tell_monitor(&disk, &["quit"]);
            });
        }
        Ok(())
    })?;
    outcome.recv_timeout(Duration::from_secs(5))??;
    Ok(())
}

/// install-erase: a node installed and booted, its disk keys sealed to its
/// TPM, then on a new TPM, as on another board or after a reset, where
/// they don't open: it comes up in install mode, saying so, and refuses to
/// write over the node on its disk until the person confirms erasing it;
/// then writes it, and boots from it to ready.
pub(super) fn install_erase_scenario() -> Result {
    let path = work().join("install-erase-disk.img");
    let disk = test_disk(&path, Image::Boot)?;
    ready_boot(&disk, false)?;
    // A new TPM: the disk's keys were sealed to the old one.
    fs::remove_dir_all(disk.with_extension("tpm"))?;
    install_from_console(&disk, "no state partition is open", true)?;
    ready_boot(&disk, false)?;
    println!(
        "xtask: a node whose disk keys don't open waits to be installed, refuses to erase its disk unconfirmed, erases it once confirmed, and boots from it to ready"
    );
    Ok(())
}

/// Boots `disk`, a node in install mode, until its console says it waits
/// to be installed because `why`, with the command at QEMU's leased
/// address, its code and the disk; installs it over the network from that
/// code, as `install_over_network` does, confirming an erase if `erase`;
/// then checks the size of the partition it wrote.
fn install_from_console(disk: &Path, why: &str, erase: bool) -> Result {
    let waiting = format!("waiting to be installed: {why}");
    let wanted = [
        waiting.as_str(),
        // The disk is optional now: `[disk]`, which cli asks for if left out.
        concat!(env!("CLI"), " node install --node 10.0.2.15 <release> "),
        // The boot disk by its kernel name, as the console lists it.
        "vda (",
    ];
    let mut seen = [false; 3];
    let mut code = None;
    let (done, outcome) = mpsc::channel();
    let mut installing = false;
    let monitor_disk = disk.to_owned();
    let booted = boot_machine_within(disk, TRIAL_TIMEOUT, |line, port| {
        for (want, seen) in wanted.iter().zip(seen.iter_mut()) {
            *seen |= line.contains(want);
        }
        if code.is_none() {
            code = shown_code(line);
        }
        if let (false, true, Some(code)) = (installing, seen.iter().all(|&seen| seen), &code) {
            installing = true;
            let (done, code, disk) = (done.clone(), code.clone(), monitor_disk.clone());
            thread::spawn(move || {
                let installed = install_over_network(port, &code, erase);
                // A refusal leaves the machine up: end it.
                if installed.is_err() {
                    let _ = tell_monitor(&disk, &["quit"]);
                }
                let _ = done.send(installed);
            });
        }
        Ok(())
    });
    let missing: Vec<&&str> = wanted
        .iter()
        .zip(seen)
        .filter(|(_, seen)| !seen)
        .map(|(want, _)| want)
        .collect();
    if !missing.is_empty() || code.is_none() {
        booted?;
        return Err(format!(
            "the machine stopped before its console showed {missing:?} and the code"
        )
        .into());
    }
    match outcome.recv_timeout(Duration::from_secs(15)) {
        Ok(result) => result?,
        Err(_) => {
            return Err(format!(
                "the install over the network never finished: {:?}",
                booted.err()
            )
            .into());
        }
    }
    // The machine rebooted, which QEMU took as its end: boot the disk it
    // wrote, as the node it is now, its state partition the size asked for.
    booted?;
    let state = state_size(disk)?;
    if state != INSTALLED_STATE {
        return Err(format!(
            "the install wrote a state partition of {state} bytes, not the {INSTALLED_STATE} asked for"
        )
        .into());
    }
    Ok(())
}

fn ready_boot(disk: &Path, replacement: bool) -> Result {
    let (ready, outcome) = mpsc::channel();
    let mut polling = false;
    let booted = boot_machine_within(disk, TRIAL_TIMEOUT, |_, port| {
        if !polling {
            polling = true;
            let ready = ready.clone();
            thread::spawn(move || {
                let _ = ready.send(ready_then_shut_down(port, replacement));
            });
        }
        Ok(())
    });
    match (outcome.recv_timeout(Duration::from_secs(15)), booted) {
        (Ok(Ok(())), Ok(_)) => Ok(()),
        (Ok(Err(err)), _) => Err(format!("the installed node: {err}").into()),
        (_, Err(err)) => Err(err),
        (Err(_), Ok(_)) => Err("the installed node powered off before it was ready".into()),
    }
}

/// The code a line of the console shows, after the words before it.
fn shown_code(line: &str) -> Option<String> {
    let after = line.split("shows the code ").nth(1)?;
    let plain: String = strip_escapes(after);
    let code: String = plain
        .chars()
        .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '-')
        .collect();
    (code.len() == 19).then_some(code)
}

/// `text` without its terminal escape sequences.
fn strip_escapes(text: &str) -> String {
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // CSI: `[`, parameters, then a final letter.
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            plain.push(c);
        }
    }
    plain
}

/// Installs the boot image's release, with the work directory's ceremony,
/// on the node in install mode behind QEMU's forward at `port`, as cli
/// does: refused unapproved, other calls refused, then approved when the
/// code is `code`, the console's; if `erase`, its disk holds a node, which
/// it refuses to write over until the erase is confirmed.
/// The `state` partition the network installs ask for, other than the
/// board's 256 MiB, so the check sees the size sent was the size written.
const INSTALLED_STATE: u64 = 320 << 20;

/// The size of the `state` partition, the GPT's second entry, of the disk
/// at `path`.
fn state_size(path: &Path) -> Result<u64> {
    let mut file = fs::File::open(path)?;
    let mut entry = [0u8; 128];
    std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(2 * 512 + 128))?;
    std::io::Read::read_exact(&mut file, &mut entry)?;
    let start = u64::from_le_bytes(entry[32..40].try_into()?);
    let end = u64::from_le_bytes(entry[40..48].try_into()?);
    Ok((end + 1 - start) * 512)
}

fn install_over_network(port: u16, code: &str, erase: bool) -> std::result::Result<(), String> {
    let address = format!("127.0.0.1:{port}");
    use bench::Consent;
    let disk = "virtio-test-disk";
    match bench::install_over(&address, code, disk, Consent::Refuse, None) {
        Err(err) if err.contains("the code wasn't approved: nothing was sent") => {}
        other => return Err(format!("an unapproved install wasn't refused: {other:?}")),
    }
    let certificate = store::client::Client::install_certificate(&address, AFTER_BOOT)
        .map_err(|err| err.to_string())?;
    let mut client =
        store::client::Client::connect_install(&address, &certificate, Some(AFTER_BOOT))
            .map_err(|err| err.to_string())?;
    match client.attest(&[0; 32]) {
        Err(err) if err.to_string().contains("install mode") => {}
        other => return Err(format!("install mode answered an attestation: {other:?}")),
    }
    let consent = if erase {
        match bench::install_over(&address, code, disk, Consent::Install, None) {
            Err(err) if err.contains("wasn't erased: nothing was sent") => {}
            other => return Err(format!("an unconfirmed erase wasn't refused: {other:?}")),
        }
        Consent::Replace
    } else {
        Consent::Install
    };
    // The disk by its kernel name, as a person reads it off the console.
    bench::install_over(&address, code, "vda", consent, Some(INSTALLED_STATE))
        .map_err(|err| format!("the approved install: {err}"))
}

/// Waits, over the API at `port`, for `node/ready`, then asks the node to
/// shut down; or says what the conditions were when it gave up.
fn ready_then_shut_down(port: u16, replacement: bool) -> std::result::Result<(), String> {
    ready_over_apid(port)?;
    let mut client = over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string())?;
    runs_only_its_release(&mut client, &Image::Boot.release(true))?;
    console_before_the_lock(&mut client)?;
    let confirmed = client
        .logs(Some("config"), 1000)
        .map_err(|err| err.to_string())?
        .iter()
        .any(|entry| {
            entry
                .text
                .contains("the TPM confirms this replacement installation")
        });
    client
        .shutdown()
        .map_err(|err| format!("shutting down over api: {err}"))?;
    if replacement != confirmed {
        return Err(format!(
            "replacement receipt expected {replacement}, observed {confirmed}"
        ));
    }
    if confirmed {
        println!("xtask: config confirmed the replacement against the live TPM");
    }
    Ok(())
}

/// The console starts early, before init turns the disk-key lock, so a
/// node whose disks don't open still shows why: init's journal has it
/// started before the lock.
fn console_before_the_lock(client: &mut store::client::Client) -> std::result::Result<(), String> {
    let journal = client
        .logs(Some("init"), 0)
        .map_err(|err| format!("reading init's journal: {err}"))?;
    let at = |text: &str| {
        journal
            .iter()
            .position(|record| record.text.starts_with(text))
    };
    match (
        at("init: started /bin/plugins/console "),
        at("init: locked the disk keys"),
    ) {
        (Some(console), Some(lock)) if console < lock => Ok(()),
        (console, lock) => Err(format!(
            "init's journal doesn't start the console before the lock: console at {console:?}, lock at {lock:?}"
        )),
    }
}

/// `release`'s manifest, which `release_key` signed, as a verifier holds a
/// node to it (`attest::vouch`): with what its stamp adds, the extensions
/// and their files, only once `db` signed the stamp, the stamp names the
/// image the node booted (`booted`, its attested authenticode) and the
/// manifest names the stamp's image; a release with no stamp, the
/// manifest alone.
pub(super) fn stamped_manifest(
    release: &release::layout::Release,
    release_key: &str,
    db: &str,
    booted: Option<[u8; 32]>,
) -> std::result::Result<release::Manifest, String> {
    let mut manifest = attest::verify_release(&release.manifest, &release.signature, release_key)?;
    if let Some(stamped) = &release.stamp {
        let stamp = attest::verify_stamp(&stamped.text, &stamped.signature, db)?;
        if Some(stamp.authenticode) != booted || !manifest.names(&stamp.image.hash) {
            return Err("the attested image doesn't lead to its release".to_owned());
        }
        manifest.extensions.extend(stamp.extensions);
        manifest.files.extend(stamp.files);
    }
    Ok(manifest)
}

/// Fails unless every program the node at `client` ran, as its
/// attestation shows, is one the release stamped at `stamped` names by
/// digest, and every program that release declares is running: nothing
/// outside its release ran.
fn runs_only_its_release(
    client: &mut store::client::Client,
    stamped: &Path,
) -> std::result::Result<(), String> {
    let nonce = [3u8; 32];
    let evidence = client
        .attest(&nonce)
        .map(attest::Evidence::from)
        .map_err(|err| format!("attesting through api: {err}"))?;
    let verified = attest::verify(&evidence, &nonce, &client.exporter())
        .map_err(|err| format!("the attestation: {err}"))?;
    let release = host::stamp::read_release(stamped).map_err(|err| err.to_string())?;
    // The release key that signed it: the project's, where one signs the
    // releases, else the ceremony's own.
    let signer = match ceremony::project().map_err(|err| err.to_string())? {
        Some(project) => project.certificate("release"),
        None => ceremony::certificate("release"),
    };
    let certificate = fs::read_to_string(signer).map_err(|err| err.to_string())?;
    let db = fs::read_to_string(ceremony::certificate("db")).map_err(|err| err.to_string())?;
    let manifest = stamped_manifest(&release, &certificate, &db, verified.image)?;
    let unexpected = attest::unexpected(&verified.programs, &manifest);
    if !unexpected.is_empty() {
        return Err(format!(
            "the node ran programs its release doesn't name: {unexpected:?}"
        ));
    }
    // Every program the stamped release declares has its record and is
    // running, and no record is of a program it doesn't declare: the boot
    // image's declarations, the stamp's added ones among them.
    let declared: Vec<String> = release::files(&release.boot, "etc/plugins/")
        .into_iter()
        .filter_map(|(entry, _)| plugin::named(&entry["etc/plugins/".len()..]).map(str::to_owned))
        .collect();
    let programs = client
        .list(&store::Collection::of("node.Program.v1.state"))
        .map_err(|err| format!("listing the programs: {err}"))?;
    let state = |name: &str| {
        programs
            .iter()
            .find(|program| program.key.id == name)
            .and_then(|program| value(String::from_utf8_lossy(&program.spec), "state"))
    };
    let stopped: Vec<&str> = declared
        .iter()
        .filter(|name| state(name).as_deref() != Some("running"))
        .map(String::as_str)
        .collect();
    if !stopped.is_empty() {
        return Err(format!(
            "programs its release declares aren't running: {}",
            stopped.join(", ")
        ));
    }
    // init, PID 1, runs every program and is none of them.
    let strangers: Vec<&str> = programs
        .iter()
        .filter(|program| {
            value(String::from_utf8_lossy(&program.spec), "pid").as_deref() != Some("1")
        })
        .map(|program| program.key.id.as_str())
        .filter(|name| !declared.iter().any(|declared| declared == name))
        .collect();
    if !strangers.is_empty() {
        return Err(format!(
            "programs run that its release doesn't declare: {}",
            strangers.join(", ")
        ));
    }
    println!(
        "xtask: every program its stamped release declares is running: {}",
        declared.join(", ")
    );
    Ok(())
}
