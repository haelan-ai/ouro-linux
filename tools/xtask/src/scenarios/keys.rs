// SPDX-License-Identifier: MPL-2.0

//! Exercise rotation of the keys that establish trust in a
//! release.

use super::plugins::copy_tree;
use super::releases::Releases;
use crate::image::Image;
use crate::interactive::tell_monitor;
use crate::scenarios::{TRIAL_TIMEOUT, boot_machine_through, over_apid, ready_over_apid};
use crate::{Result, bench, ceremony, credentials, work};
use lab::{LABEL, has, value, wait_until};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;
use std::{fs, thread};

/// A copy of the run's ceremony, as an organization of its own in a
/// cli home of its own (`<dir>/.cli`, organization `name`), with
/// the admin's credentials: a scenario that changes keys changes these,
/// never the run's, which every other scenario shares. Its nodes, cloned
/// from the first boot, trust the same keys to begin with.
pub(super) fn fork_ceremony(dir: &Path, name: &str) -> Result<PathBuf> {
    let home = dir.join(concat!(".", env!("CLI")));
    let organization = home.join("organizations").join(name);
    let _ = fs::remove_dir_all(&organization);
    for part in ["public", "private"] {
        copy_tree(&ceremony::dir().join(part), &organization.join(part))?;
    }
    fs::copy(credentials::admin_path(), organization.join("admin.pki"))?;
    Ok(home)
}

/// cli in the cli home `home`, organization `organization`: what
/// it said, and whether it succeeded.
pub(super) fn tool_in(
    cli: &Path,
    home: &Path,
    organization: &str,
    args: &[&str],
) -> std::result::Result<(bool, String), String> {
    let output = Command::new(cli)
        .args(args)
        .env(host::variable("HOME"), home)
        .env(host::variable("ORGANIZATION"), organization)
        .env_remove(host::variable("SIGNER"))
        .env_remove(host::variable("CREDENTIALS"))
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!(concat!("running ", env!("CLI"), ": {err}"), err = err))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    for line in text.lines() {
        println!(
            concat!("[{}] ", env!("CLI"), " {}: {line}"),
            LABEL.get(),
            args.join(" "),
            line = line
        );
    }
    Ok((output.status.success(), text))
}

/// Rotate db, as an organization does: `cli organization rotate db` on a
/// forked ceremony replaces db on the node, which reboots twice and keeps
/// its disks; a release stamped with the new db (`cli release stamp`) is
/// then the one the node boots, and an upgrade to it commits.
pub(super) fn rotate_db(disk: &Path, releases: &Releases) -> Result {
    let dir = work().join("rotate-db");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    let home = fork_ceremony(&dir, "rotate")?;
    let organization = home.join("organizations/rotate");
    let cli = releases.cli.clone();
    let stamped = dir.join("stamped.tar");
    let (done, outcome) = mpsc::channel();
    let mut started = false;
    boot_machine_through(disk, Duration::from_secs(900), |line, port| {
        if started || !line.starts_with("reboot: the hostname is") {
            return Ok(());
        }
        started = true;
        let (done, home, organization, cli, stamped) = (
            done.clone(),
            home.clone(),
            organization.clone(),
            cli.clone(),
            stamped.clone(),
        );
        let machine = disk.to_owned();
        thread::spawn(move || {
            LABEL.set("rotate-db");
            let checked = (|| -> std::result::Result<(), String> {
                let connect =
                    || over_apid(port, Some(Duration::from_secs(5))).map_err(|err| err.to_string());
                let held = |client: &mut store::client::Client| {
                    client
                        .get(&store::Key::new("boot", "boot.SecureBoot.v1.state", "held"))
                        .ok()
                        .flatten()
                        .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
                        .unwrap_or_default()
                };
                let before = held(&mut connect()?);
                let address = format!("127.0.0.1:{port}");
                let (rotated, said) = tool_in(
                    &cli,
                    &home,
                    "rotate",
                    &["organization", "rotate", "db", "--node", &address, "--yes"],
                )?;
                if !rotated {
                    return Err(format!(
                        concat!(env!("CLI"), " organization rotate db failed: {said}"),
                        said = said
                    ));
                }
                let mut last = String::new();
                wait_until("the new db to be taken", Duration::from_secs(480), || {
                    let Ok(mut client) = connect() else {
                        return Ok(false);
                    };
                    last = held(&mut client);
                    Ok(has(&last, "phase", "done"))
                })
                .map_err(|err| format!("{err}: {last:?}"))?;
                let db = |text: &str| value(text, "db").map(|db| format!("db={db}"));
                if db(&last).is_none() || db(&last) == db(&before) {
                    return Err(format!(
                        "db didn't change: before {before:?}, after {last:?}"
                    ));
                }
                ready_over_apid(port)?;
                // A release stamped for the rotated organization: signed
                // with the new db, which the node's firmware now holds.
                let generic = Image::Reboot.release(false).to_string_lossy().into_owned();
                let (ok, said) = tool_in(
                    &cli,
                    &home,
                    "rotate",
                    &[
                        "release",
                        "stamp",
                        "--organization",
                        &organization.to_string_lossy(),
                        &generic,
                        &stamped.to_string_lossy(),
                    ],
                )?;
                if !ok {
                    return Err(format!(
                        concat!(env!("CLI"), " release stamp with the new db failed: {said}"),
                        said = said
                    ));
                }
                // This ceremony alone has promoted the new signer. Use
                // the same local anchors for review and for the upload.
                let mut upload = Command::new(&cli);
                upload
                    .env(host::variable("HOME"), &home)
                    .env(host::variable("ORGANIZATION"), "rotate")
                    .env_remove(host::variable("SIGNER"))
                    .env_remove(host::variable("CREDENTIALS"))
                    .args(["upgrade", &stamped.to_string_lossy(), "--node", &address])
                    .arg("--credentials")
                    .arg(organization.join("admin.pki"));
                bench::sent(upload)?;
                let slot = store::Key::new("boot", "boot.Slot.v1.state", "B");
                wait_until("the new db's release to commit", TRIAL_TIMEOUT * 2, || {
                    let Ok(mut client) = connect() else {
                        return Ok(false);
                    };
                    Ok(client.get(&slot).ok().flatten().is_some_and(|r| {
                        let spec = String::from_utf8_lossy(&r.spec).into_owned();
                        has(&spec, "committed", "true") && has(&spec, "booted", "true")
                    }))
                })?;
                connect()?.shutdown().map_err(|err| err.to_string())
            })();
            // A failed check leaves the machine up: end it, so the failure,
            // not a timeout, is what the run reports.
            if checked.is_err() {
                let _ = tell_monitor(&machine, &["quit"]);
            }
            let _ = done.send(checked);
        });
        Ok(())
    })?;
    match outcome.recv_timeout(Duration::from_secs(15)) {
        Ok(Ok(())) => {}
        Ok(Err(err)) => return Err(err.into()),
        Err(_) => return Err("the machine stopped before the rotation was done".into()),
    }
    println!(
        "xtask: cli organization rotate db replaced db on the node over two reboots, its disks \
         kept; a release stamped with the new db was upgraded to and committed"
    );
    Ok(())
}

/// `bytes` in base64, as the intents that carry files take them.
fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (at, b)| n | u32::from(*b) << (16 - 8 * at));
        for at in 0..4 {
            if at <= chunk.len() {
                out.push(LETTERS[(n >> (18 - 6 * at) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// db rotation: a new db, the ceremony's key and one more entry, written
/// as an authenticated update the KEK signed, through `boot.SecureBoot.v1.action`:
/// the node seals its disk keys ahead to the PCR 7 the write will leave,
/// writes it, and takes it on the boot after, two reboots in all; then
/// `held` says done with the new db, both volumes are open with nothing
/// sealed ahead left, and the node is ready. Before it, one signed by
/// another ceremony's KEK is staged and fails at the firmware, after one
/// reboot, with db unchanged and the disks open; the boot after leaves
/// nothing sealed ahead.
pub(super) fn db_rotation(disk: &Path) -> Result {
    let ceremony = ceremony::ceremony();
    let db = |extra: u8| -> std::result::Result<Vec<u8>, String> {
        let ours = release::der(&ceremony.read("db")?).ok_or("the ceremony's db doesn't read")?;
        let mut list = host::secureboot::list(
            &host::secureboot::CERT_X509,
            &[[&host::secureboot::OWNER[..], &ours].concat()],
        );
        list.extend(host::secureboot::list(
            &host::secureboot::CERT_SHA256,
            &[[&host::secureboot::OWNER[..], &[extra; 32]].concat()],
        ));
        Ok(list)
    };
    let foreign = work().join("db-rotation-foreign");
    let _ = fs::remove_dir_all(&foreign);
    let stranger = host::ceremony::Ceremony::new(&foreign);
    ceremony::found(&stranger)?;
    let wrong = base64(&host::secureboot::update(
        &stranger,
        "db",
        &db(8)?,
        (2020, 1, 1, 0, 0, 0),
    )?);
    let right = base64(&host::secureboot::update(
        &ceremony,
        "db",
        &db(7)?,
        (2021, 1, 1, 0, 0, 0),
    )?);
    let intent = |update: &str| {
        format!(
            "api:\n  namespace: boot\n  kind: SecureBoot\n  version: v1\n  facet: action\nspec:\n  variable: db\n  update: {update}\n"
        )
    };
    let held = |client: &mut store::client::Client| -> String {
        client
            .get(&store::Key::new("boot", "boot.SecureBoot.v1.state", "held"))
            .ok()
            .flatten()
            .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
            .unwrap_or_default()
    };
    let (done, outcome) = mpsc::channel();
    let mut started = false;
    boot_machine_through(disk, Duration::from_secs(600), |line, port| {
        if started || !line.starts_with("reboot: the hostname is") {
            return Ok(());
        }
        started = true;
        let done = done.clone();
        let (wrong, right) = (intent(&wrong), intent(&right));
        let machine = disk.to_owned();
        thread::spawn(move || {
            let checked = (|| -> std::result::Result<String, String> {
                let connect =
                    || over_apid(port, Some(Duration::from_secs(5))).map_err(|err| err.to_string());
                let mut client = connect()?;
                let before = held(&mut client);
                let db = |text: &str| value(text, "db").map(|db| format!("db={db}"));
                let volumes = |ahead_allowed: bool| -> std::result::Result<(), String> {
                    let mut client = connect()?;
                    for volume in ["state", "pki"] {
                        let spec = client
                            .get(&store::Key::new(
                                "storage",
                                "storage.Volume.v1.state",
                                volume,
                            ))
                            .map_err(|err| err.to_string())?
                            .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
                            .unwrap_or_default();
                        if spec.is_empty() || (!ahead_allowed && has(&spec, "ahead", "yes")) {
                            return Err(format!(
                                "{volume} isn't open, or still sealed ahead: {spec:?}"
                            ));
                        }
                    }
                    Ok(())
                };
                // Staged, it reboots once, and the firmware refuses the write.
                let _ = client.apply(&wrong);
                let mut last = String::new();
                wait_until(
                    "the foreign db write to fail",
                    Duration::from_secs(300),
                    || {
                        let Ok(mut client) = connect() else {
                            return Ok(false);
                        };
                        last = held(&mut client);
                        Ok(has(&last, "phase", "failed"))
                    },
                )
                .map_err(|err| format!("{err}: {last:?}"))?;
                if db(&last) != db(&before) {
                    return Err(format!(
                        "a foreign db write changed db: before {before:?}, after {last:?}"
                    ));
                }
                volumes(true)?;
                // One more boot, and nothing sealed ahead is left.
                connect()?.reboot().map_err(|err| err.to_string())?;
                wait_until("the node to go down", Duration::from_secs(60), || {
                    Ok(connect().is_err())
                })?;
                ready_over_apid(port)?;
                volumes(false)?;
                let mut client = connect()?;
                match client.apply(&right) {
                    Ok((true, _)) => {}
                    other => return Err(format!("the db write was refused: {other:?}")),
                }
                // Two reboots; the API drops and comes back each time.
                let mut last = String::new();
                wait_until("the db write to be taken", Duration::from_secs(480), || {
                    let Ok(mut client) = connect() else {
                        return Ok(false);
                    };
                    last = held(&mut client);
                    Ok(has(&last, "phase", "done"))
                })
                .map_err(|err| format!("{err}: {last:?}"))?;
                if db(&last).is_none() || db(&last) == db(&before) {
                    return Err(format!(
                        "db didn't change: before {before:?}, after {last:?}"
                    ));
                }
                ready_over_apid(port)?;
                volumes(false)?;
                let mut client = connect()?;
                client.shutdown().map_err(|err| err.to_string())?;
                Ok(last)
            })();
            // A failed check leaves the machine up: end it, so the failure,
            // not a timeout, is what the run reports.
            if checked.is_err() {
                let _ = tell_monitor(&machine, &["quit"]);
            }
            let _ = done.send(checked);
        });
        Ok(())
    })?;
    match outcome.recv_timeout(Duration::from_secs(15)) {
        Ok(Ok(_)) => {}
        Ok(Err(err)) => return Err(err.into()),
        Err(_) => return Err("the machine stopped before the db write was taken".into()),
    }
    println!(
        "xtask: a db write another ceremony signed failed with the disks opening as before; \
         the KEK's was sealed ahead for, written and taken over two reboots, the disks \
         opening on the new PCR 7, and the node ready"
    );
    Ok(())
}
