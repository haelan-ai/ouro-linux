// SPDX-License-Identifier: MPL-2.0

//! Prepare release variants and check upgrade, rollback and
//! refusal.

use super::cluster::UPGRADE_BOARD;
use super::expectations::{
    BACK_STEPS, BROKEN_STEPS, MISMATCHED_STEPS, ON_A_STEPS, REBOOT_STEPS, TAMPER_STEPS,
    TAMPERED_STEPS, TO_BROKEN_STEPS, UPGRADE_STEPS,
};
use super::history::history_back;
use super::organization::upgrades_hide_what_their_reader_cant_read;
use crate::image::{Image, TESTS, base, board, fixtures, initramfs};
use crate::interactive::tell_monitor;
use crate::kernel::kernel;
use crate::scenarios::{
    AFTER_BOOT, TRIAL_TIMEOUT, boot_machine, boot_machine_within, fixture, missing, over_apid,
};
use crate::{Result, TARGET, bench, ceremony, exec, root, shipping, stamp, work};
use lab::{has, value, wait_until};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

/// What the scenarios after the first boot boot, upgrade to or tamper
/// with, built once before they start.
pub(super) struct Releases {
    /// The image each boots first, with `fixtures/reboot`, signed.
    pub(super) reboot: release::layout::Release,
    /// cli, built for this computer, which `organization` runs.
    pub(super) cli: PathBuf,
    /// The upgrade, as a person would send it through cli's upgrade:
    /// its release, stamped with an extension the organization added,
    /// `visitor`, whose plugin must run before slot B commits; its fixture
    /// extension differs from the one on the disk.
    pub(super) upgrade: PathBuf,
    /// The upgrade's own release, without `visitor`, with its fixture's
    /// hash tree changed by a byte, at the top of the tree, so it isn't the
    /// extension the image pins, nor the one on the disk: its slot must
    /// never commit.
    pub(super) mismatched: PathBuf,
    /// An image that can't start.
    pub(super) broken: PathBuf,
    /// The upgrade's image with one byte changed, past its headers, so
    /// it's still an arm64 PE file, with its release's own manifest: no
    /// release names it.
    pub(super) tampered: PathBuf,
    /// The same, with a manifest that names it, signed with the release
    /// key, as a thief of the release key could: its db signature no
    /// longer matches. It carries the upgrade's fixture extension, which
    /// goes to the extensions partition not in use.
    pub(super) forged: PathBuf,
}

impl Releases {
    pub(super) fn build(scenarios: &[&str]) -> Result<Self> {
        let reboot = initramfs(Image::Reboot)?;
        kernel(Image::Reboot, &reboot)?;
        // Build the second board once before any guests start. The two
        // cluster scenarios can then consume the same immutable release.
        let mut boards = vec![Image::Boot.board()];
        if scenarios
            .iter()
            .any(|name| matches!(*name, "cluster-upgrade" | "cluster-rollout"))
        {
            boards.push(UPGRADE_BOARD);
        }
        shipping::build(&boards)?;
        for &board in &boards[1..] {
            let image = Image::Board(board);
            shipping::take(board, image)?;
            bench::stamp(&image.release(false), &image.release(true), &[])?;
        }
        shipping::take(Image::Boot.board(), Image::Boot)?;
        bench::stamp(&Image::Boot.release(false), &Image::Boot.release(true), &[])?;
        kernel(Image::Upgrade, &initramfs(Image::Upgrade)?)?;
        kernel(Image::Broken, &initramfs(Image::Broken)?)?;
        let upgrade = host::upgrade::read(&Image::Upgrade.release(true))?;
        let added = visitor()?;

        let mut mismatched = upgrade.clone();
        let pin = release::pins(&mismatched.boot)?
            .into_iter()
            .find(|pin| pin.name == "fixture")
            .ok_or("the upgrade image doesn't pin the fixture")?;
        let (_, fixture) = mismatched
            .extensions
            .iter_mut()
            .find(|(name, _)| name == "fixture")
            .ok_or("the upgrade release has no fixture")?;
        // The tree starts after the image's last block, with a superblock.
        fixture[pin.size.next_multiple_of(4096) as usize + 4096] ^= 1;
        let file = work().join("releases/mismatched/stamped.tar");
        host::stamp::write_release(&file, &mismatched)?;

        let mut tampered = upgrade.clone();
        let middle = tampered.boot.len() / 2;
        tampered.boot[middle] ^= 0xff;
        let forged = forged_release(tampered.clone())?;
        // Each is a release file, as a person would be handed one.
        let dir = work().join("releases/tampered");
        host::stamp::write_release(&dir.join("stamped.tar"), &tampered)?;
        host::stamp::write_release(&dir.join("forged.tar"), &forged)?;
        let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        // The plugin examples' programs, for the node.
        exec(Command::new(&cargo).current_dir(root()).args([
            "build",
            "--release",
            "-p",
            "hello",
            "-p",
            "facts",
            "-p",
            "lookup",
            "--target",
            TARGET,
        ]))?;
        let releases = Releases {
            reboot: host::upgrade::read(&Image::Reboot.release(true))?,
            cli: bench::cli()?,
            upgrade: added,
            mismatched: file,
            broken: Image::Broken.release(true),
            tampered: dir.join("stamped.tar"),
            forged: dir.join("forged.tar"),
        };
        // Every file, including an intentionally damaged image, must
        // decode as a stamped release before any scenario starts.
        for file in [
            &releases.upgrade,
            &releases.mismatched,
            &releases.broken,
            &releases.tampered,
            &releases.forged,
        ] {
            host::upgrade::read(file)?;
        }
        Ok(releases)
    }
}

/// The upgrade's generic release, stamped as an organization that adds its
/// own extension stamps it: `visitor`, packed as `cli extension pack`
/// packs a folder, which holds the fixture's resident program at
/// `bin/visitor` and declares it a plugin, `plugins/visitor`.
fn visitor() -> Result<PathBuf> {
    let dir = work().join("extensions/visitor");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("bin"))?;
    fs::create_dir_all(dir.join("plugins"))?;
    let resident = root().join("target").join(TARGET).join("release/resident");
    fs::copy(&resident, dir.join("bin/visitor"))
        .map_err(|err| format!("{}, the fixture's program: {err}", resident.display()))?;
    fs::write(
        dir.join("plugins/visitor.yaml"),
        "description: test program a second extension carries, to check a plugin from an extension added later\npath: /extensions/visitor/bin/visitor\n",
    )?;
    let extension = bench::pack(&dir)?;
    let fixture = fixture(Image::Upgrade.variant("fixture"))?;
    let file = work().join("releases/visitor/stamped.tar");
    stamp::with_stranger(
        &Image::Upgrade.release(false),
        &file,
        fixture,
        Some(extension),
    )?;
    Ok(file)
}

/// Upgrade: an upgrade whose fixture extension isn't the one its image
/// pins never commits, and the node goes back to slot A with its own
/// fixture; the upgrade as an organization stamps it, with its own
/// extension `visitor` added, goes to slot B and `extensions-b`, starts
/// the plugin `visitor` declares, and commits.
pub(super) fn upgrade_scenario(disk: &Path, releases: &Releases) -> Result {
    let console = boot_machine(disk, |line, port| {
        if line.starts_with("reboot: the hostname is") {
            bench::damaged(
                port,
                &releases.mismatched,
                "hash tree doesn't come to the pinned root hash",
            )
            .map_err(|err| format!("upgrading over api: {err}"))?;
        }
        Ok(())
    })?;
    missing("upgrade's first", &REBOOT_STEPS, &console)?;

    // The firmware boots slot B once, on trial; its fixture never opens,
    // so after two minutes the node goes back to slot A.
    let mut protected = false;
    let console = boot_machine_within(disk, TRIAL_TIMEOUT, |line, port| {
        if line.starts_with("config: protecting shared state during trial of slot B") {
            let mut admin = over_apid(port, Some(AFTER_BOOT))?;
            let document = "api:\n  namespace: time\n  kind: Sync\n  version: v1\n  facet: configuration\nspec:\n  servers:\n    - trial.invalid\n";
            match admin.apply(document) {
                Ok((false, rows))
                    if rows.iter().any(|v| {
                        v.rejection
                            .as_deref()
                            .is_some_and(|s| s.contains("shared state is read-only"))
                    }) =>
                {
                    protected = true
                }
                other => {
                    return Err(format!(
                        "trial write was not refused by the persistence barrier: {other:?}"
                    )
                    .into());
                }
            }
        }
        Ok(())
    })?;
    missing("upgrade's second", &MISMATCHED_STEPS, &console)?;
    if !protected {
        return Err("the failing trial did not check a new configuration submission".into());
    }

    // Back on slot A, with the fixture from the extensions partition the
    // upgrade didn't touch, upgrade again, with the fixture the image pins.
    // First: the try that went back is on record, and says why.
    let console = boot_machine(disk, |line, port| {
        if line.starts_with("reboot: the hostname is") {
            let mut client = over_apid(port, Some(AFTER_BOOT))?;
            // The try is a persisted record, which the history puts back
            // before its anchor.
            history_back(&mut client)?;
            let tried = client
                .get(&store::Key::of("boot.Try.v1.state", "B"))?
                .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
                .unwrap_or_default();
            let back = has(&tried, "phase", "went-back") || has(&tried, "phase", "failed");
            let explained = store::Read::of(tried.as_bytes())
                .all("why")
                .any(|why| why == "the extensions its image pins aren't all mounted");
            if !back || !explained {
                return Err(format!(
                    "slot B's try isn't on record as gone back, with why: {tried:?}"
                )
                .into());
            }
            bench::send(port, &releases.upgrade)
                .map_err(|err| format!("upgrading over api: {err}"))?;
        }
        Ok(())
    })?;
    missing("upgrade's third", &BACK_STEPS, &console)?;

    // The firmware boots slot B once; once it commits, with the added
    // plugin running, the host reboots it.
    let console = boot_machine(disk, |line, port| {
        if line.starts_with("boot: slot B works") {
            let mut client = over_apid(port, Some(AFTER_BOOT))?;
            wait_running(&mut client, "visitor")?;
            went_down_in_order(&mut client)?;
            upgrades_hide_what_their_reader_cant_read(&mut client, port)?;
            client
                .reboot()
                .map_err(|err| format!("rebooting over api: {err}"))?;
        }
        Ok(())
    })?;
    missing("upgrade's fourth", &UPGRADE_STEPS, &console)?;
    println!(
        "xtask: upgraded over apid to slot B with a fixture extension that wasn't the one \
         its image pins, which never committed, and came back on slot A with its own \
         fixture; upgraded again with a changed fixture extension and the added \
         extension visitor, which went to extensions-b, booted it once, started \
         visitor's plugin and committed it, its reboot down in order with the upgrade's \
         answer kept"
    );
    Ok(())
}

/// The reboot an upgrade asked for went down in order: the history says
/// the shutdown before this boot was orderly with nothing lost, and the
/// upgrade's answer, a persisted record its program wrote just before the
/// node went down, is back and says done once the slot commits.
fn went_down_in_order(client: &mut store::client::Client) -> Result {
    history_back(client)?;
    let anchor = client
        .get(&store::Key::only("history.Anchor.v1.state"))?
        .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
        .unwrap_or_default();
    if !has(&anchor, "shutdown", "orderly") || !has(&anchor, "lost", "0") {
        return Err(format!("after the upgrade's reboot the anchor says {anchor:?}").into());
    }
    let answers = store::Collection::of("boot.Upgrade.v1.result");
    wait_until(
        "the upgrade's answer to say done",
        Duration::from_secs(30),
        || {
            Ok(client
                .list(&answers)
                .map_err(|err| err.to_string())?
                .iter()
                .any(|answer| has(String::from_utf8_lossy(&answer.spec), "phase", "done")))
        },
    )?;
    Ok(())
}

/// Every program init starts is in a cgroup of its own, and each the run's
/// image declares with `memory=` or `cpu=` is held to them: its
/// `node.Program.v1.state` says `cgroup=`, and `memory-max=` and
/// `cpu-max=` as the kernel holds them, which match its declaration.
/// Programs are matched by their `program=` path, whatever they declare.
pub(super) fn program_limits(
    client: &mut store::client::Client,
) -> std::result::Result<(), String> {
    let programs = client
        .list(&store::Collection::of("node.Program.v1.state"))
        .map_err(|err| format!("listing the programs over api: {err}"))?;
    let field = |spec: &str, name: &str| value(spec, name);
    let mut held = 0;
    let (board, _) = board(Image::Run.board()).map_err(|err| err.to_string())?;
    let mut sources = base(&board).map_err(|err| err.to_string())?;
    sources.extend(fixtures(&TESTS).map_err(|err| err.to_string())?);
    for selected in sources {
        let path = selected.path.as_str();
        let declared = selected.declaration;
        if declared.memory.is_none() && declared.cpu.is_none() {
            continue;
        }
        let Some(program) = programs.iter().find(|program| {
            field(&String::from_utf8_lossy(&program.spec), "program").as_deref() == Some(path)
        }) else {
            return Err(format!("{path} declares limits but has no program state"));
        };
        let spec = String::from_utf8_lossy(&program.spec).into_owned();
        let wanted = [
            ("memory-max", declared.memory.map(|bytes| bytes.to_string())),
            (
                "cpu-max",
                declared
                    .cpu
                    .map(|time| format!("{time} {}", plugin::CPU_PERIOD)),
            ),
        ];
        for (key, value) in wanted {
            if let Some(value) = value
                && field(&spec, key).as_deref() != Some(value.as_str())
            {
                return Err(format!(
                    "{path} declares {key} {value}, and its program state says {spec:?}"
                ));
            }
        }
        held += 1;
    }
    if held == 0 {
        return Err("no program the run's image declares has limits to check".into());
    }
    // Every program init starts, that is: init itself, PID 1, is the
    // root every group is under.
    for program in &programs {
        let spec = String::from_utf8_lossy(&program.spec);
        if field(&spec, "pid").as_deref() != Some("1") && field(&spec, "cgroup").is_none() {
            return Err(format!(
                "{} runs in no cgroup of its own: {spec:?}",
                program.key
            ));
        }
    }
    Ok(())
}

/// Waits up to 30 s for the plugin `name` to be running, as init says in
/// `node.Program.v1.state/<name>`, saying what it had if it isn't.
fn wait_running(client: &mut store::client::Client, name: &str) -> Result {
    let key = store::Key::of("node.Program.v1.state", name);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let spec = client
            .get(&key)
            .map_err(|err| format!("reading {name}'s program state over api: {err}"))?
            .map(|program| String::from_utf8_lossy(&program.spec).into_owned());
        if spec
            .as_deref()
            .is_some_and(|spec| has(spec, "state", "running"))
        {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!("the plugin {name} wasn't running after 30s: {spec:?}").into());
        }
        thread::sleep(Duration::from_millis(250));
    }
}

/// Rollback: an upgrade to an image that can't start goes to slot B, whose
/// kernel panics, and the firmware goes back to slot A, still committed.
pub(super) fn rollback(disk: &Path, releases: &Releases) -> Result {
    let console = boot_machine(disk, |line, port| {
        if line.starts_with("reboot: the hostname is") {
            bench::send(port, &releases.broken)
                .map_err(|err| format!("upgrading over api: {err}"))?;
        }
        Ok(())
    })?;
    missing("rollback's first", &TO_BROKEN_STEPS, &console)?;
    // The firmware boots slot B once, and its kernel panics, which restarts
    // the machine; with BootNext spent, the firmware goes back to slot A.
    let console = boot_machine(disk, |_, _| Ok(()))?;
    missing("rollback's second", &BROKEN_STEPS, &console)?;
    let console = boot_machine(disk, |line, _| {
        if line.starts_with("reboot: the hostname is") {
            tell_monitor(disk, &["quit"])?;
        }
        Ok(())
    })?;
    missing("rollback's third", &ON_A_STEPS, &console)?;
    println!(
        "xtask: upgraded to an image that can't start, which panicked, and came back on slot A"
    );
    Ok(())
}

/// Tamper: under Secure Boot, the node refuses an upgrade no release
/// names; the forged one it installs, the firmware refuses to start, and
/// the node comes back on slot A, and reboots when the host asks.
pub(super) fn tamper(disk: &Path, releases: &Releases) -> Result {
    let console = boot_machine(disk, |line, port| {
        let send = |file: &Path| bench::send(port, file);
        if line.starts_with("reboot: the hostname is") {
            // Staging it is refused, and the client is told why.
            match bench::damaged(
                port,
                &releases.tampered,
                "the stamp doesn't name its boot image",
            ) {
                Err(err) if err.to_string().contains("the node refused the release") => {}
                other => return Err(format!("staging a tampered release got {other:?}").into()),
            }
        }
        if line.starts_with("boot: refused the upgrade: release") {
            send(&releases.forged)?;
        }
        Ok(())
    })?;
    missing("tamper's first", &TAMPER_STEPS, &console)?;
    // The firmware refuses slot B and goes back to slot A.
    let console = boot_machine(disk, |line, port| {
        if line.starts_with("reboot: the hostname is") {
            let mut client = over_apid(port, Some(AFTER_BOOT))?;
            client
                .reboot()
                .map_err(|err| format!("rebooting over api: {err}"))?;
        }
        Ok(())
    })?;
    missing("tamper's second", &TAMPERED_STEPS, &console)?;
    println!(
        "xtask: under Secure Boot, refused an upgrade no release names, installed a forged \
         one, which the firmware refused, and came back on slot A; rebooted when the host \
         asked over apid"
    );
    Ok(())
}

/// The lab vouches for the altered bytes all the way to the firmware.
/// Keep the invalid EFI signature so Secure Boot itself must refuse them.
fn forged_release(mut changed: release::layout::Release) -> Result<release::layout::Release> {
    let development = ceremony::ceremony();
    let signed = changed.stamp.as_ref().ok_or("missing development stamp")?;
    let mut record =
        attest::verify_stamp(&signed.text, &signed.signature, &development.read("db")?)?;
    let mut manifest = attest::verify_release(
        &changed.manifest,
        &changed.signature,
        &development.read("release")?,
    )?;
    let image = manifest
        .images
        .iter_mut()
        .find(|image| **image == record.image)
        .ok_or("the development manifest doesn't name its stamped image")?;
    image.hash = release::hash(&changed.boot, stamp::sha256).ok_or("not a PE file")?;
    record.image = image.clone();
    changed.name = "forged".to_owned();
    manifest.release = changed.name.clone();
    record.release = changed.name.clone();
    (changed.manifest, changed.signature) = stamp::sign_manifest(&manifest)?;
    stamp::detached(&mut changed, record)?;
    Ok(host::stamp::CheckedRelease::verify(&development, changed)?.into_release())
}
