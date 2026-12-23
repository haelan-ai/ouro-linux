// SPDX-License-Identifier: MPL-2.0

//! Start at `run`. Each scenario gets its own copy of the initial disk or
//! builds a new machine. The dispatcher selects work by name.

mod boundary;
mod cluster;
mod continuity;
mod expectations;
mod hardware;
mod history;
mod installation;
mod keys;
mod models;
mod network;
mod organization;
mod plugins;
mod records;
mod releases;
mod retained_upgrade;

use crate::image::{Image, initramfs};
use crate::interactive::{qemu, tell_monitor};
use crate::kernel::{kernel, signed, variables};
use crate::scenarios::boundary::{boundary_over_apid, resolvable_follows};
use crate::scenarios::cluster::{
    cluster, cluster_rollout, cluster_upgrade, envelope_upgrade, member_fetch,
};
use crate::scenarios::continuity::{access, from_baseline, orderly_twice, unclean_shutdown};
pub(super) use crate::scenarios::expectations::check;
use crate::scenarios::expectations::{
    EXTENSION_STEPS, FENCE_STEPS, KERNEL_STEPS, LOCK_STEPS, ON_A_STEPS, REACH_STEPS,
    RECOVERY_STEPS, REPLAY_STEPS, WATCHDOG_ARMED, WATCHDOG_DISARMED,
};
use crate::scenarios::hardware::{
    clock_floor, document, lock_fail, model_fetch, network_boot, reinstall, second_disk,
};
use crate::scenarios::history::insecure;
#[cfg(test)]
pub(super) use crate::scenarios::history::mirror_token;
use crate::scenarios::history::{offer, replayed};
pub(super) use crate::scenarios::installation::smoke;
pub(super) use crate::scenarios::installation::smoke_installed;
use crate::scenarios::installation::try_scenario;
use crate::scenarios::installation::{install_erase_scenario, install_mode_scenario};
use crate::scenarios::keys::{db_rotation, rotate_db};
use crate::scenarios::network::{lease_replay, penetration, stress};
use crate::scenarios::organization::organization_scenario;
use crate::scenarios::plugins::{drill, plugin_examples};
#[cfg(test)]
pub(super) use crate::scenarios::records::series_schema_keys;
#[cfg(test)]
pub(super) use crate::scenarios::records::undescribed;
use crate::scenarios::records::{faults_over_apid, read_disk_over_apid};
use crate::scenarios::releases::{Releases, rollback, tamper, upgrade_scenario};
use crate::{
    Result, TARGET, bench, ceremony, credentials, exec, extensions, models as model_files, root,
};
use crate::{secureboot, shipping, stamp, work};
use lab::{LABEL, clone_node};
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

/// The size of the test disk the machine boots with: 768 MiB, in the
/// default layout, which leaves the `models` partition about 190 MiB.
pub(super) const TEST_DISK_SIZE: u64 = 768 << 20;

/// How long `run` waits for init to power the machine off.
const BOOT_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a boot that tries a slot that never commits may take: the
/// boot plugin gives it two minutes before going back, and the boot and
/// the shutdown come on top.
pub(super) const TRIAL_TIMEOUT: Duration = Duration::from_secs(180);

/// Builds everything, boots it in QEMU and checks the console for each step
/// of a good boot (see `check`): the first boot, then each scenario after
/// it (`SCENARIOS`) on its own copy of that node. `names` picks scenarios:
/// none runs them all but the `NIGHTLY` ones, `--all` those too;
/// `first-boot` alone runs only the first boot; `--list` lists them;
/// `--alone` runs the named ones that make nodes of their own (`FRESH`)
/// without the first boot, so a change that breaks it in flight doesn't
/// hold them up.
pub(super) fn run(names: &[String]) -> Result {
    let alone = names.iter().any(|name| name == "--alone");
    let names: Vec<String> = names
        .iter()
        .filter(|name| *name != "--alone")
        .cloned()
        .collect();
    let names = &names[..];
    if names.iter().any(|name| name == "--list") {
        println!("first-boot");
        println!("retained-upgrade (by itself, requires make baseline)");
        for name in SCENARIOS {
            let nightly = if PENDING.contains(&name) {
                " (pending: by name only)"
            } else if NIGHTLY.contains(&name) {
                " (nightly: --all or by name)"
            } else {
                ""
            };
            println!("{name}{nightly}");
        }
        return Ok(());
    }
    // This experiment needs the two real releases and their shared test
    // organization. The regular fixture images have a separate root.
    if names == ["retained-upgrade"] {
        shipping::lab_keys()?;
        let _lock = machines_lock("waiting for the other QEMU run to end")?;
        LABEL.set("retained-upgrade");
        retained_upgrade::run()?;
        println!("xtask: scenario retained-upgrade: passed");
        return Ok(());
    }
    let names: Vec<&'static str> = if names.is_empty() {
        SCENARIOS
            .into_iter()
            .filter(|name| !NIGHTLY.contains(name) && !PENDING.contains(name))
            .collect()
    } else if names.iter().any(|name| name == "--all") {
        SCENARIOS
            .into_iter()
            .filter(|name| !PENDING.contains(name))
            .collect()
    } else {
        let mut picked = Vec::new();
        for name in names {
            match SCENARIOS.iter().find(|known| *known == name) {
                Some(known) => picked.push(*known),
                None if name == "first-boot" => {}
                None => {
                    return Err(format!(
                        "no scenario {name}; there are first-boot, {}",
                        SCENARIOS.join(", ")
                    )
                    .into());
                }
            }
        }
        picked
    };
    if alone && (names.is_empty() || names.iter().any(|name| !FRESH.contains(name))) {
        return Err(format!(
            "--alone runs only scenarios that make nodes of their own, by name: {}",
            FRESH.join(", ")
        )
        .into());
    }
    // One run at a time on this computer, whatever its work directory:
    // each boots machines of several GB, and side by side they've taken
    // the computer down. Held until this run ends.
    shipping::lab_keys()?;
    let _lock = machines_lock("another `cargo xtask run` is going; waiting for it to end")?;
    if alone {
        return scenarios(&work().join("run-disk.img"), &names);
    }
    let initramfs = initramfs(Image::Run)?;
    let generic = fs::read(kernel(Image::Run, &initramfs)?)?;
    let efi = signed(Image::Run)?;
    // The image boots stamped with the ceremony's anchors, and its generic
    // build holds only the placeholder.
    let anchors = stamp::anchors()?.encode().into_bytes();
    let holds = efi.windows(anchors.len()).any(|window| window == anchors);
    let unstamped = release::anchors(&generic)
        .is_some_and(|place| generic[place].iter().all(|byte| *byte == 0));
    if !holds || !unstamped {
        return Err(
            "the run image isn't the generic build stamped with the ceremony's anchors".into(),
        );
    }
    // A new test disk every run; the second boot keeps what the first left.
    let disk = test_disk(&work().join("run-disk.img"), Image::Run)?;
    // Any free port on the host, so a `boot` left running doesn't clash.
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let mut qemu = qemu(&disk, port)?;
    // A restart or a kernel panic ends the run, instead of starting the
    // machine again.
    qemu.arg("-no-reboot");
    qemu.stdin(Stdio::null()).stdout(Stdio::piped());

    let mut child = qemu
        .spawn()
        .map_err(|err| format!("qemu-system-aarch64: {err}"))?;

    let stdout = child.stdout.take().expect("stdout is piped");
    let (lines, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if lines.send(line).is_err() {
                break;
            }
        }
    });

    let deadline = Instant::now() + BOOT_TIMEOUT;
    let mut console = Vec::new();
    // What the host read through apid, once apid says it is serving.
    let mut from_host = None;
    // The kernel's fault records, once the disk has grown.
    let mut faults = None;
    let mut waiting = false;
    let mut reconnected = false;

    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(line) => {
                let line = line?.trim_end_matches('\r').to_owned();
                println!("{line}");
                if from_host.is_none() && line.starts_with("api: serving") {
                    from_host = Some(thread::spawn(move || read_disk_over_apid(port)));
                }
                // The client can shut the machine down as soon as the
                // carrier returns. Finish the socket and disk checks
                // before releasing it, while the API is still available.
                waiting |= line.starts_with("client: waiting for the host");
                reconnected |= line.contains(expectations::RECONNECTED);
                if waiting && reconnected && faults.is_none() {
                    let read = from_host.take().map(|reading| reading.join());
                    let boundary = boundary_over_apid(port);
                    from_host = Some(thread::spawn(move || match (read, boundary) {
                        (Some(Ok(Ok(read))), Ok(boundary)) => Ok(format!("{read}; {boundary}")),
                        (Some(Ok(Err(err))), _) | (_, Err(err)) => Err(err),
                        _ => Err("the host's read never finished".to_owned()),
                    }));
                    tell_monitor(&disk, &["block_resize disk 1G"])?;
                    faults = Some(faults_over_apid(port, &disk));
                    tell_monitor(&disk, &["set_link net off"])?;
                }
                if line.starts_with("client: eth0 lost its carrier") {
                    tell_monitor(&disk, &["set_link net on"])?;
                }
                console.push(line);
            }
            // QEMU closed its stdout, so it has exited.
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                child.kill()?;
                return Err(format!(
                    "the machine did not power off within {}s",
                    BOOT_TIMEOUT.as_secs()
                )
                .into());
            }
        }
    }

    let status = child.wait()?;
    if !status.success() {
        return Err(format!("QEMU exited with {status}").into());
    }

    let mut missing = check(&console);
    // The node's own partitions are LUKS2 on the disk, and the config it
    // saved, and the keys, aren't there in the clear.
    let (pki, state) = layout::node_partitions(&disk, 1 << 20)?;
    for (name, bytes, plain) in [
        ("pki", &pki, &b"-----BEGIN"[..]),
        ("state", &state, &b"network.Link"[..]),
    ] {
        if !bytes.starts_with(b"LUKS\xba\xbe") {
            missing.push(format!("the {name} partition encrypted"));
        } else if bytes.windows(plain.len()).any(|w| w == plain) {
            missing.push(format!("the {name} partition holding nothing in the clear"));
        }
    }
    // The firmware measured into the TPM the very image xtask built and
    // signed.
    let expected = format!(
        "boot: the firmware measured this image as sha256:{}",
        secureboot::authenticode(&efi)?
    );
    if !console.iter().any(|line| line.contains(&expected)) {
        missing.push(format!("\"{expected}\""));
    }
    for step in RECOVERY_STEPS
        .iter()
        .chain(&LOCK_STEPS)
        .chain(&FENCE_STEPS)
        .chain(&REACH_STEPS)
        .chain(&EXTENSION_STEPS)
    {
        if !console.iter().any(|line| line.contains(step)) {
            missing.push(format!("\"{step}\""));
        }
    }
    for (step, what) in KERNEL_STEPS {
        if !console.iter().any(|line| line.contains(step)) {
            missing.push(what.to_owned());
        }
    }
    // Every mount init makes took, cgroup v2's included.
    if let Some(failed) = console
        .iter()
        .find(|line| line.starts_with("init: mounting") && line.contains("failed"))
    {
        missing.push(format!("init's mounts, but it said \"{failed}\""));
    }
    if !console.iter().any(|line| line.contains(WATCHDOG_ARMED)) {
        missing.push(format!("init printing \"{WATCHDOG_ARMED}\""));
    }
    if console.iter().any(|line| line.contains(WATCHDOG_DISARMED)) {
        missing.push("the watchdog armed through shutdown, which init disarmed".to_owned());
    }
    match faults {
        None => missing.push("the disk growing, for the kernel's fault records".to_owned()),
        Some(Ok(said)) => println!("xtask: {said}"),
        Some(Err(err)) => missing.push(format!("the kernel's fault records: {err}")),
    }
    match from_host.map(|reading| reading.join()) {
        None => missing.push("apid serving the store".to_owned()),
        Some(Ok(Ok(size))) => println!("xtask: read the test disk over apid from the host: {size}"),
        Some(Ok(Err(err))) => {
            missing.push(format!("the host reading the test disk over api: {err}"))
        }
        Some(Err(_)) => missing.push("the host reading the test disk over apid".to_owned()),
    }
    if !missing.is_empty() {
        return Err(format!("the console is missing: {}", missing.join("; ")).into());
    }

    println!(
        "xtask: mounted, served the store to a client over its socket, \
         ran a controller that followed its input, alone wrote its output \
         and held its input until it had cleaned up, \
         published the test disk, published the links and brought eth0 up, \
         leased eth0 10.0.2.15/24 over DHCP, routed beyond the subnet, \
         resolved a name through the resolver, \
         relayed reads and config to the host over apid and refused direct writes there, refused writes to the read-only root, \
         followed a lost carrier and a grown disk, \
         restarted a failing program with growing waits, reaped every child, \
         shut down on request, killed the holdout, powered off cleanly"
    );

    println!("xtask: scenario first-boot: passed");
    if names.is_empty() {
        return Ok(());
    }
    scenarios(&disk, &names)
}

/// The scenarios after the first boot, by name. Each boots its own copy of
/// the node the first boot left (`clone_node`), the way a VM is cloned, so
/// they run side by side, and one failing hides nothing of the others.
/// The scenarios a plain `cargo xtask run` leaves out, for their cost:
/// CI runs them nightly, with `--all`.
const NIGHTLY: [&str; 1] = ["model-fetch"];

/// Scenarios that make nodes of their own, from nothing, and need nothing
/// of the first boot: `--alone` runs them without it.
const FRESH: [&str; 13] = [
    "try",
    "reinstall-tpm",
    "install-mode",
    "install-erase",
    "organization",
    "plugin-examples",
    "drill",
    "cluster",
    "cluster-upgrade",
    "cluster-rollout",
    "envelope-upgrade",
    "member-fetch",
    "from-baseline",
];

/// Scenarios written ahead of what they check, which runs leave out until
/// it lands: run them by name. Rotating the Secure Boot db waits on the
/// firmware taking the write.
const PENDING: [&str; 2] = ["db-rotation", "rotate-db"];

/// `try` and `organization` boot their own new nodes, of the image `boot` and
/// `try` run.
const SCENARIOS: [&str; 34] = [
    "replay",
    "reinstall-tpm",
    "upgrade",
    "rollback",
    "tamper",
    "insecure",
    "try",
    "install-mode",
    "install-erase",
    "organization",
    "offer",
    "clock-floor",
    "second-disk",
    "network-boot",
    "lock-fail",
    "reinstall",
    "from-baseline",
    "document",
    "db-rotation",
    "rotate-db",
    "unclean-shutdown",
    "access",
    "orderly-twice",
    "stress",
    "lease-replay",
    "penetration",
    "plugin-examples",
    "drill",
    "model-fetch",
    "cluster",
    "member-fetch",
    "cluster-upgrade",
    "cluster-rollout",
    "envelope-upgrade",
];

/// Runs the scenarios `names` on copies of `disk`, as the first boot left
/// it, side by side, each console line led by its scenario's name; then
/// says how each went, and fails if one did.
fn scenarios(disk: &Path, names: &[&'static str]) -> Result {
    let releases = Releases::build(names)?;
    let releases = &releases;
    // A single job still boots all members needed by a cluster scenario.
    let jobs = match std::env::var("XTASK_JOBS") {
        Ok(value) => value
            .parse::<std::num::NonZeroUsize>()
            .map_err(|_| "XTASK_JOBS must be a positive number of scenarios")?
            .get(),
        Err(std::env::VarError::NotPresent) => names.len().max(1),
        Err(err) => return Err(err.into()),
    };
    let mut results = Vec::new();
    for group in names.chunks(jobs) {
        thread::scope(|scope| {
            let running: Vec<_> = group
                .iter()
                .map(|&name| {
                    let handle = scope.spawn(move || {
                        LABEL.set(name);
                        scenario(disk, name, releases).map_err(|err| err.to_string())
                    });
                    (name, handle)
                })
                .collect();
            running
                .into_iter()
                .map(|(name, handle)| {
                    let result = handle
                        .join()
                        .unwrap_or_else(|_| Err("its thread panicked".to_owned()));
                    (name, result)
                })
                .for_each(|outcome| results.push(outcome));
        });
    }
    let mut failed = Vec::new();
    for (name, result) in results {
        match result {
            Ok(()) => println!("xtask: scenario {name}: passed"),
            Err(err) => {
                println!("xtask: scenario {name}: FAILED: {err}");
                failed.push(name);
            }
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!("scenarios failed: {}", failed.join(", ")).into())
    }
}

/// The scenario `name`, on its own copy of the node at `disk`.
fn scenario(disk: &Path, name: &str, releases: &Releases) -> Result {
    if name == "try" {
        return try_scenario();
    }
    if name == "install-mode" {
        return install_mode_scenario();
    }
    if name == "install-erase" {
        return install_erase_scenario();
    }
    if name == "reinstall-tpm" {
        return installation::reinstall_tpm();
    }
    if name == "organization" {
        return organization_scenario(&releases.cli);
    }
    if name == "plugin-examples" {
        return plugin_examples(&releases.cli);
    }
    if name == "drill" {
        return drill(&releases.cli);
    }
    if name == "cluster" {
        return cluster();
    }
    if name == "cluster-upgrade" {
        return cluster_upgrade();
    }
    if name == "cluster-rollout" {
        return cluster_rollout();
    }
    if name == "envelope-upgrade" {
        return envelope_upgrade();
    }
    if name == "member-fetch" {
        return member_fetch();
    }
    if name == "from-baseline" {
        return from_baseline(&releases.cli);
    }
    let disk = clone_node(disk, name)?;
    prepare(&disk, &releases.reboot)?;
    match name {
        "replay" => replay(&disk),
        "upgrade" => upgrade_scenario(&disk, releases),
        "rollback" => rollback(&disk, releases),
        "tamper" => tamper(&disk, releases),
        "insecure" => insecure(&disk),
        "offer" => offer(&disk),
        "clock-floor" => clock_floor(&disk),
        "second-disk" => second_disk(&disk),
        "network-boot" => network_boot(&disk),
        "lock-fail" => lock_fail(&disk),
        "reinstall" => reinstall(&disk, releases),
        "document" => document(&disk),
        "db-rotation" => db_rotation(&disk),
        "rotate-db" => rotate_db(&disk, releases),
        "unclean-shutdown" => unclean_shutdown(&disk),
        "access" => access(&disk, releases),
        "orderly-twice" => orderly_twice(&disk),
        "model-fetch" => model_fetch(&disk),
        "stress" => stress(&disk),
        "lease-replay" => lease_replay(&disk),
        "penetration" => penetration(&disk),
        _ => Err(format!("no scenario {name}").into()),
    }
}

/// The fixture extension, laid out as its author would and packed by the
/// release CLI (`extension pack` and `extension add`): `/bin/resident`,
/// a test program; `/share/check`, a line to read back (another for the
/// upgrade's, `variant`, so another root hash); `/share/block`, one 4 KiB
/// block of `x`, which a scenario flips a byte of; and `/plugins`, which
/// brings resident twice, as `resident` and as `stranger`. The lab makes a second stamp without
/// stranger after the CLI accepts the whole fixture. See `stamp::with_stranger`.
pub(super) fn fixture(variant: Option<&extensions::Variant>) -> Result<release::layout::Extension> {
    let check = variant
        .and_then(|variant| {
            variant
                .args
                .iter()
                .find_map(|arg| arg.strip_prefix("CHECK="))
        })
        .unwrap_or("fixture: read through dm-verity");
    let label = variant.map_or("fixture", |variant| variant.label);
    let dir = work().join("extensions").join(label).join("fixture");
    let _ = fs::remove_dir_all(&dir);
    for folder in ["bin", "share", "plugins"] {
        fs::create_dir_all(dir.join(folder))?;
    }
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    exec(Command::new(&cargo).current_dir(root()).args([
        "build",
        "--release",
        "--target",
        TARGET,
        "--package",
        &format!("resident@{}", env!("CARGO_PKG_VERSION")),
        "--package",
        &format!("duty@{}", env!("CARGO_PKG_VERSION")),
    ]))?;
    let resident = root().join("target").join(TARGET).join("release/resident");
    fs::copy(&resident, dir.join("bin/resident"))?;
    let duty = root().join("target").join(TARGET).join("release/duty");
    fs::copy(&duty, dir.join("bin/duty"))?;
    fs::write(dir.join("share/check"), format!("{check}\n"))?;
    fs::write(dir.join("share/block"), [b'x'; 4096])?;
    fs::write(
        dir.join("plugins/resident.yaml"),
        "description: test program the fixture extension carries, started from its launch file\npath: /extensions/fixture/bin/resident\n",
    )?;
    fs::write(
        dir.join("plugins/stranger.yaml"),
        "description: test program the fixture extension carries as a stranger, which its stamp didn't accept\npath: /extensions/fixture/bin/resident\n",
    )?;
    // Acting for a document: it owns duty, and may act for that
    // namespace's documents, holding only what each names.
    fs::write(
        dir.join("plugins/duty.yaml"),
        "description: test program the fixture extension carries, which acts for a signed Duty document with what that document names\npath: /extensions/fixture/bin/duty\njudge:\n  - duty\ntype:\n  - duty.Ping.v1\n  - duty.Ping.v1.state\n  - duty.Pong.v1\n  - duty.Pong.v1.state\ndelegate: yes\nreach:\n  - state\n",
    )?;
    bench::pack(&dir)
}

/// Readies a copy of the first boot's node for its scenario: `reboot`, the
/// image with `fixtures/reboot`, on the boot partition as slot A, and the
/// rest, such as the saved config, as the first boot left it; and a byte
/// of the fixture extension's data flipped on the disk, in `/share/block`,
/// the one block of `x`, which dm-verity must turn into an I/O error,
/// while the rest still reads.
pub(super) fn prepare(disk: &Path, reboot: &release::layout::Release) -> Result {
    layout::write_boot(disk, &reboot.boot)?;
    shipping::place(
        &release::pins(&reboot.boot)?,
        &reboot.extensions,
        "fixture",
        |offset, image, tree| {
            layout::write_extension_at(disk, layout::Slot::A, offset, image, tree)
        },
    )
}

/// Replay: the node comes back with the config it saved, its history
/// whole and proven, and the first boot's recovery showing, whose new
/// phrase the admin fetches once; a Resolver naming a name server that
/// doesn't answer turns `network/resolvable` false, and back; then it
/// reboots when asked over the API, and the recovery, seen, shows no more.
fn replay(disk: &Path) -> Result {
    let console = boot_machine(disk, |line, port| {
        if line.starts_with("reboot: the hostname is") {
            let mut client = over_apid(port, Some(AFTER_BOOT))?;
            replayed(&mut client)?;
            let settings = client
                .config(Some("network"))
                .map_err(|err| format!("reading the config through api: {err}"))?;
            resolvable_follows(&mut client, &settings)?;
            // A bare ID and an address with no persistent proposal are
            // two different refusals. Neither can change the config.
            let id = "0".repeat(64);
            let address = format!("fixture.Report.v1.state/{id}");
            for (source, reason) in [
                (&id, "based-on needs one record, <type>[/<id>]"),
                (&address, "based-on needs a persistent proposal"),
            ] {
                let (active, verdicts) = client.apply_from(&settings, source)?;
                let expected = format!("{reason}: {source}");
                if active
                    || !verdicts
                        .iter()
                        .any(|v| v.rejection.as_ref() == Some(&expected))
                {
                    return Err(
                        format!("an apply citing {source} got {active}, {verdicts:?}").into(),
                    );
                }
            }
            if client.config(Some("network"))? != settings {
                return Err("a refused proposal changed the network config".into());
            }
            client
                .reboot()
                .map_err(|err| format!("rebooting over api: {err}"))?;
        }
        Ok(())
    })?;
    missing("replay's first", &REPLAY_STEPS, &console)?;
    let console = boot_machine(disk, |line, port| {
        if line.starts_with("reboot: the hostname is") {
            let mut client = over_apid(port, Some(AFTER_BOOT))?;
            if recovered(&mut client)? {
                return Err("the attestation still shows an acknowledged recovery".into());
            }
            tell_monitor(disk, &["quit"])?;
        }
        Ok(())
    })?;
    missing("replay's second", &ON_A_STEPS, &console)?;
    println!(
        "xtask: came back with the config it saved, its history proven, the first boot's \
         recovery shown and its new phrase fetched once; network/resolvable went false for \
         a name server that doesn't answer, and back; rebooted when asked, and the \
         recovery, seen, showed no more"
    );
    Ok(())
}

/// Waits, over the API at `port`, for `node/ready`; or says what the
/// conditions were when it gave up.
pub(super) fn ready_over_apid(port: u16) -> std::result::Result<(), String> {
    credentials::admin().map_err(|err| err.to_string())?;
    lab::ready_over_apid(port, &credentials::admin_path(), TRIAL_TIMEOUT)
}

/// How long the administrator's node may take, from its first boot through
/// the upgrade to its shutdown.
pub(super) const ORGANIZATION_TIMEOUT: Duration = Duration::from_secs(600);

/// The lock every run of test machines takes, one for the whole
/// computer (`target/machines.lock`, in this tree's target whatever the
/// work directory), saying `waiting` while another holds it; held until
/// the returned file is dropped.
pub(super) fn machines_lock(waiting: &str) -> Result<fs::File> {
    let dir = root().join("target");
    fs::create_dir_all(&dir)?;
    let lock = fs::File::create(dir.join("machines.lock"))?;
    if lock.try_lock().is_err() {
        println!("xtask: {waiting}");
        lock.lock()?;
    }
    Ok(lock)
}

/// Boots `disk` until the machine restarts or powers off, printing its
/// console and calling `on_line` with each line and apid's port, and
/// returns the console.
pub(super) fn boot_machine(
    disk: &Path,
    on_line: impl FnMut(&str, u16) -> Result,
) -> Result<Vec<String>> {
    boot_machine_within(disk, BOOT_TIMEOUT, on_line)
}

/// As `boot_machine`, giving the machine `timeout` to restart.
pub(super) fn boot_machine_within(
    disk: &Path,
    timeout: Duration,
    on_line: impl FnMut(&str, u16) -> Result,
) -> Result<Vec<String>> {
    variables(disk)?;
    lab::boot_machine_within(disk, &secureboot::code()?, timeout, on_line)
}

/// As `boot_machine_within`, but through the machine's restarts, as a
/// machine runs, until it powers off; apid stays at the one port.
pub(super) fn boot_machine_through(
    disk: &Path,
    timeout: Duration,
    on_line: impl FnMut(&str, u16) -> Result,
) -> Result<Vec<String>> {
    variables(disk)?;
    lab::boot_machine_through(disk, &secureboot::code()?, timeout, on_line)
}

/// Fails if no line of `console` holds one of `steps`, naming the `which`
/// boot. A kernel line starts with its timestamp, so a step may be anywhere
/// in its line.
pub(super) fn missing(which: &str, steps: &[&str], console: &[String]) -> Result {
    let missing: Vec<&str> = steps
        .iter()
        .filter(|step| !console.iter().any(|line| line.contains(*step)))
        .copied()
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the {which} boot's console is missing: {}",
            missing.join("; ")
        )
        .into())
    }
}

/// How long the host waits for apid once a boot's console says it may
/// call, and for each call: the machine may still be bringing eth0 up.
pub(super) const AFTER_BOOT: Duration = Duration::from_secs(60);

/// A client of the machine's apid, forwarded to `port` on the host, as the
/// admin, whose credentials the access CA signed, signing as the test
/// signer, whose calls each wait at most `timeout`: the lab's, with the
/// work directory's credentials, made first if they aren't.
pub(super) fn over_apid(
    port: u16,
    timeout: Option<Duration>,
) -> std::io::Result<store::client::Client> {
    let made = credentials::admin().and(credentials::signer());
    made.map_err(|err| std::io::Error::other(err.to_string()))?;
    lab::over_apid(
        port,
        &credentials::admin_path(),
        Some(&credentials::signer_path()),
        timeout,
    )
}

/// Whether the machine's attestation, verified here, says break-glass
/// recovery was used.
pub(super) fn recovered(client: &mut store::client::Client) -> Result<bool> {
    let nonce = [7u8; 32];
    let evidence = client
        .attest(&nonce)
        .map(attest::Evidence::from)
        .map_err(|err| format!("attesting over api: {err}"))?;
    Ok(attest::verify(&evidence, &nonce, &client.exporter())?.recovered)
}

/// A TLS handshake with apid by openssl (Homebrew's, which has ML-KEM),
/// as the admin, with `options`, such as which groups to offer: what it
/// says it negotiated, or why it failed.
pub(super) fn handshake(port: u16, options: &[&str]) -> std::result::Result<String, String> {
    let admin = credentials::admin().map_err(|err| err.to_string())?;
    let dir = work().join("handshake");
    fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    for (name, pem) in [
        ("ca", &admin.ca),
        ("cert", &admin.certificate),
        ("key", &admin.key),
    ] {
        fs::write(dir.join(name), pem).map_err(|err| err.to_string())?;
    }
    let output = Command::new("/opt/homebrew/bin/openssl")
        .args([
            "s_client",
            "-brief",
            "-connect",
            &format!("127.0.0.1:{port}"),
        ])
        .args(["-servername", "node", "-CAfile"])
        .arg(dir.join("ca"))
        .arg("-cert")
        .arg(dir.join("cert"))
        .arg("-key")
        .arg(dir.join("key"))
        .args(options)
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("openssl: {err}"))?;
    let _ = fs::remove_dir_all(&dir);
    let text = String::from_utf8_lossy(&output.stderr).into_owned();
    if text.contains("Protocol version") {
        Ok(text)
    } else {
        Err(text)
    }
}

/// Opens a watch on the whole store through apid, and returns how many
/// records its snapshot holds.
pub(super) fn count_over_apid(port: u16) -> std::result::Result<usize, String> {
    let mut watch = over_apid(port, Some(Duration::from_secs(1)))
        .map_err(|err| err.to_string())?
        .watch_all()
        .map_err(|err| err.to_string())?;
    match watch.next_event().map_err(|err| err.to_string())? {
        store::Event::Snapshot(records) if !records.is_empty() => Ok(records.len()),
        other => Err(format!("the whole-store watch began with {other:?}")),
    }
}

/// Makes a new node of `image` on a test disk at `path`, as an
/// organization makes one: `cli node install` of the image's stamped
/// release, with the work directory's ceremony, which lays the disk out
/// for the image's board, checks the release and each extension it pins,
/// writes them, and gives the node its identity. Returns the path.
pub(super) fn test_disk(path: &Path, image: Image) -> Result<PathBuf> {
    ceremony::ready()?;
    credentials::signer()?;
    bench::install(
        &ceremony::dir(),
        &credentials::signer_path(),
        &image.release(true),
        path,
        TEST_DISK_SIZE,
    )?;
    // The test model on the models partition, as an organization would
    // put one there; `cli node install` writes none.
    let (models, _) = model_files::partition()?;
    layout::write_models(path, &models)?;
    // A new TPM with it, as a new machine has.
    match fs::remove_dir_all(path.with_extension("tpm")) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err.into()),
        _ => {}
    }
    // A new data disk with it, made blank by `qemu`.
    match fs::remove_file(path.with_extension("nvme")) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err.into()),
        _ => {}
    }
    match fs::remove_file(path.with_extension("vars")) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err.into()),
        _ => {}
    }
    Ok(path.to_owned())
}
