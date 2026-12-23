// SPDX-License-Identifier: MPL-2.0

//! Observe device changes, clocks, disk locks and reinstallation from a
//! guest.

use super::expectations::ON_A_STEPS;
use super::releases::Releases;
use crate::image::Image;
use crate::interactive::tell_monitor;
use crate::kernel::signed;
use crate::scenarios::{
    AFTER_BOOT, boot_machine, boot_machine_within, missing, over_apid, test_disk,
};
use crate::terminal::{Organization, Tool};
use crate::{Result, bench, ceremony, credentials, models, work};
use lab::{has, value};
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{fs, thread};

/// Clock floor: a machine whose real-time clock starts at 1970, as a
/// board's with no battery does, where no certificate is valid yet. init
/// steps the clock forward to when the image was made, and says so; the
/// API takes the admin's credentials at once, before time is synchronized.
pub(super) fn clock_floor(disk: &Path) -> Result {
    fs::write(disk.with_extension("rtc"), "1970-01-01T00:00:00\n")?;
    let mut read = None;
    let console = boot_machine(disk, |line, port| {
        if read.is_none() && line.starts_with("api: serving") {
            let mut client = over_apid(port, Some(AFTER_BOOT))?;
            let time = client.conditions(Some("time"))?;
            let synchronized = time.iter().any(|c| c.name == "synchronized" && c.status);
            read = Some(synchronized);
            tell_monitor(disk, &["quit"])?;
        }
        Ok(())
    })?;
    if !console
        .iter()
        .any(|line| line.starts_with("init: the clock read "))
    {
        return Err("init never said the clock read before the image was made".into());
    }
    match read {
        Some(false) => {}
        Some(true) => {
            return Err(
                "time was synchronized by the first read, so it can't show the floor let it in"
                    .into(),
            );
        }
        None => return Err("the API never served".into()),
    }
    println!(
        "xtask: a clock starting at 1970 was set forward to the image's time, and the API took \
         the admin's credentials before time was synchronized"
    );
    Ok(())
}

/// Second disk: a node with another node's disk beside it, as the NVMe,
/// its own EFI partition, state, pki and models all there, as a USB stick
/// or a disk moved from another machine would be. The node boots from its
/// own, on slot A as before, and leaves the other alone: it mounts no EFI
/// partition, opens no volume and grows nothing there, so not a byte of it
/// changes.
pub(super) fn second_disk(disk: &Path) -> Result {
    let other = disk.with_extension("nvme");
    let _ = fs::remove_file(&other);
    let qemu = layout::Layout {
        boot: 256 << 20,
        extensions: 128 << 20,
        tee: false,
        state: layout::STATE,
    };
    layout::write(&other, 1 << 30, &qemu, b"another disk's image\n")?;
    let before = models::sha256(&other)?;
    let console = boot_machine(disk, |line, _| {
        if line.starts_with("reboot: slot A is committed") {
            tell_monitor(disk, &["quit"])?;
        }
        Ok(())
    })?;
    missing("second-disk", &ON_A_STEPS, &console)?;
    if models::sha256(&other)? != before {
        return Err("the node wrote to the other disk beside its own".into());
    }
    println!(
        "xtask: with another node's disk beside it, the node booted its own slot A, and \
         mounted, opened and changed nothing on the other"
    );
    Ok(())
}

/// Network boot: the signed image handed to the firmware, as a network
/// boot does, so it was started from no partition and the stub records
/// none. The volume plugin says at once there's no boot disk, so no state
/// or pki to open; storage/opened holds; and init turns the lock without
/// waiting out its 60 s backstop.
pub(super) fn network_boot(disk: &Path) -> Result {
    fs::write(disk.with_extension("kernel"), signed(Image::Reboot)?)?;
    let console = boot_machine(disk, |line, _| {
        if line.starts_with("init: locked the disk keys") {
            tell_monitor(disk, &["quit"])?;
        }
        Ok(())
    })?;
    for wanted in [
        "volumes: no boot disk, so no state to open",
        "volumes: no boot disk, so no pki to open",
        "init: locked the disk keys",
    ] {
        if !console.iter().any(|line| line.contains(wanted)) {
            return Err(format!("network-boot: the console never said \"{wanted}\"").into());
        }
    }
    if console
        .iter()
        .any(|line| line.contains("didn't finish in time"))
    {
        return Err("network-boot: init waited out its backstop to turn the lock".into());
    }
    println!(
        "xtask: booted from no partition, the node said there was no boot disk to open, and \
         turned the lock without waiting out the backstop"
    );
    Ok(())
}

/// Lock fail: the TPM goes away once the volume plugin has found the boot
/// disk, so init can't turn the disk-key lock. It says so loudly, starts
/// nothing that runs after the lock (no network, no API), and stops
/// petting the watchdog, which restarts the machine within its timeout.
pub(super) fn lock_fail(disk: &Path) -> Result {
    let tpm = disk.with_extension("tpm");
    let mut stopped = false;
    let console = boot_machine_within(disk, Duration::from_secs(120), |line, _| {
        if !stopped && line.starts_with("volumes: the node booted from") {
            stopped = true;
            Command::new("pkill")
                .arg("-f")
                .arg(format!("swtpm.*dir={}", tpm.display()))
                .status()?;
        }
        Ok(())
    })?;
    let failed = console
        .iter()
        .position(|line| line.contains("init: LOCKING THE DISK KEYS FAILED"))
        .ok_or("init never said it failed to lock the disk keys")?;
    let after = &console[failed..];
    for program in ["/bin/plugins/network", "/bin/plugins/api"] {
        if after
            .iter()
            .any(|line| line.starts_with(&format!("init: started {program} ")))
        {
            return Err(format!("{program} started after the lock failed").into());
        }
    }
    println!(
        "xtask: with the TPM gone, init said it couldn't lock the disk keys, started nothing \
         after the lock, and the watchdog restarted the machine"
    );
    Ok(())
}

/// Reinstall: the disk installed again, new partition GUIDs and all, on
/// the same machine, its firmware variables kept, so their boot entries
/// name the old disk's partitions. The boot plugin points slot A's stale
/// entry at this disk's, and an upgrade then reaches slot B and commits.
pub(super) fn reinstall(disk: &Path, releases: &Releases) -> Result {
    let vars = disk.with_extension("vars");
    let kept = disk.with_extension("vars-kept");
    fs::copy(&vars, &kept)?;
    test_disk(disk, Image::Reboot)?;
    fs::rename(&kept, &vars)?;
    let mut sent = false;
    let console = boot_machine(disk, |line, port| {
        if !sent && line.starts_with("api: serving") {
            sent = true;
            bench::send(port, &releases.upgrade)
                .map_err(|err| format!("upgrading over api: {err}"))?;
        }
        Ok(())
    })?;
    if !console.iter().any(|line| {
        line.contains("names slot A on another partition, which the firmware can't find; pointing it at this disk's")
    }) {
        return Err("the boot plugin never pointed slot A's stale entry at this disk".into());
    }
    // Slot B, committed, is the slot this boot came from: its entry is
    // BootCurrent, so its state says booted; the slots' entries, read
    // here, say which one the firmware took if not.
    let mut slots = Vec::new();
    let console = boot_machine(disk, |line, port| {
        if line.starts_with("boot: slot B works; committed it") {
            let mut client = over_apid(port, Some(AFTER_BOOT))?;
            for slot in ["A", "B"] {
                let spec = client
                    .get(&store::Key::new("boot", "boot.Slot.v1.state", slot))?
                    .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
                    .unwrap_or_default();
                slots.push((slot, spec));
            }
            tell_monitor(disk, &["quit"])?;
        }
        Ok(())
    })?;
    missing(
        "reinstall's upgrade",
        &["boot: slot B works; committed it"],
        &console,
    )?;
    let booted = |slot: &str| {
        slots
            .iter()
            .any(|(name, spec)| *name == slot && has(spec, "booted", "true"))
    };
    if !booted("B") {
        return Err(format!(
            "slot B committed, but this boot didn't come from its entry; the slots say {slots:?}"
        )
        .into());
    }
    println!(
        "xtask: reinstalled with the firmware's variables kept, the stale slot A entry was \
         pointed at the new disk, and an upgrade reached slot B and committed"
    );
    Ok(())
}

/// eth0's counters: its state has packets in and out, received packets
/// grow over ten seconds of DHCP and name lookups, and the type's schema
/// says they're measurements, which a known-good mark leaves out.
pub(super) fn link_counts(client: &mut store::client::Client) -> Result {
    let key = store::Key::new("network", "network.Link.v1.state", "eth0");
    let mut received = || -> Result<u64> {
        let spec = client
            .get(&key)?
            .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
            .unwrap_or_default();
        if value(&spec, "tx_packets").is_none() {
            return Err(format!("eth0's state has no tx_packets: {spec:?}").into());
        }
        value(&spec, "rx_packets")
            .and_then(|rx| rx.parse().ok())
            .ok_or_else(|| format!("eth0's state has no rx_packets: {spec:?}").into())
    };
    let before = received()?;
    thread::sleep(Duration::from_secs(10));
    let after = received()?;
    if after <= before {
        return Err(
            format!("eth0's rx_packets didn't grow in 10 s: {before}, then {after}").into(),
        );
    }
    let schema = client
        .get(&store::Key::new(
            "network",
            "network.Link.v1.state.schema",
            "default",
        ))?
        .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
        .unwrap_or_default();
    let field = schema
        .split("  - name: ")
        .find(|field| field.starts_with("rx_packets\n"))
        .unwrap_or_default();
    if !field.contains("value: measurement") {
        return Err(
            format!("network.Link.v1.state's rx_packets isn't a measurement: {schema:?}").into(),
        );
    }
    Ok(())
}

/// Acting for a document: the fixture extension's `duty` program owns the
/// `duty` namespace, whose kind marks its `intents` field `grants: x`. A
/// Duty document naming `duty.Ping.v1` is refused while its signer, the
/// test signer, holds `w` alone, and taken signed by one that holds
/// `x:duty.Ping` too. Then `duty` acts for it: its ping is taken, its pong
/// refused, and the history names the document as the ping's requester.
pub(super) fn document(disk: &Path) -> Result {
    const DUTY: &str = "api:\n  namespace: duty\n  kind: Duty\n  version: v1\nspec:\n  name: d\n  intents:\n    - duty.Ping.v1\n";
    const SAID: [&str; 2] = [
        "duty: acting for duty/duty.Duty.v1/d, duty.Ping.v1 taken",
        "duty: acting for duty/duty.Duty.v1/d, duty.Pong.v1 refused: acting for a document, it asks only for the intents that names, not duty.Pong.v1",
    ];
    let (mut applied, mut checked) = (false, false);
    let mut heard = [false; 2];
    let console = boot_machine(disk, |line, port| {
        for (said, heard) in SAID.iter().zip(heard.iter_mut()) {
            *heard |= line.contains(said);
        }
        if !applied && line.starts_with("reboot: the hostname is") {
            applied = true;
            let mut client = over_apid(port, Some(AFTER_BOOT))?;
            let refused = |verdicts: &[store::Verdict]| {
                verdicts
                    .iter()
                    .filter_map(|v| v.rejection.clone())
                    .collect::<Vec<_>>()
                    .join("; ")
            };
            match client.apply(DUTY) {
                Ok((false, verdicts))
                    if refused(&verdicts).contains("which its signer may not run") => {}
                other => {
                    return Err(
                        format!("a signer without x:duty.Ping granted it: {other:?}").into(),
                    );
                }
            }
            let granting = credentials::issue(
                &ceremony::dir(),
                "signer",
                "duty",
                &["w", "x:duty.Ping"],
                &work().join("duty.signer.pki"),
            )?;
            client.sign_as(&granting)?;
            match client.apply(DUTY) {
                Ok((true, _)) => {}
                other => return Err(format!("the signed Duty document got {other:?}").into()),
            }
            // The ping's change, its requester the document.
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                let changes = client
                    .list(&store::Collection::new(
                        "history",
                        "history.Change.v1.state",
                    ))
                    .map_err(|err| err.to_string())?;
                let named = changes.iter().any(|change| {
                    let spec = String::from_utf8_lossy(&change.spec);
                    value(&spec, "intent").is_some_and(|i| i.starts_with("duty.Ping.v1/"))
                        && value(&spec, "requester")
                            .is_some_and(|r| r.starts_with("duty/duty.Duty.v1/d, through user "))
                });
                if named {
                    break;
                }
                if Instant::now() > deadline {
                    return Err("the history names no ping asked for duty/duty.Duty.v1/d".into());
                }
                thread::sleep(Duration::from_secs(1));
            }
            checked = true;
        }
        // Quit only once the history is read and the console has said both.
        if checked && heard.iter().all(|heard| *heard) {
            checked = false;
            tell_monitor(disk, &["quit"])?;
        }
        Ok(())
    })?;
    if !applied {
        return Err(format!("the node never came up: {} lines", console.len()).into());
    }
    for said in SAID {
        if !console.iter().any(|line| line.contains(said)) {
            return Err(format!("the console never said: {said}").into());
        }
    }
    println!(
        "xtask: a Duty document's grants were refused to a signer without x on them and taken \
         from one with it; the duty program, acting for it, had its ping taken and its pong \
         refused, and the history names the document as the ping's requester"
    );
    Ok(())
}

/// Model fetch: a published model applied by its document, as `make model`
/// does, which the node fetches from its source; `cli model chat`
/// says how far the download is as it goes, then starts the chat, which
/// ends with nothing to say. It fetches over the internet: nightly.
pub(super) fn model_fetch(disk: &Path) -> Result {
    const MODEL: &str = "smollm2-135m";
    let dir = work().join("model-fetch");
    fs::create_dir_all(dir.join("home"))?;
    let document = dir.join(format!("{MODEL}.yaml"));
    fs::write(&document, models::document(MODEL)?)?;
    let signer = work().join("signer.pki").to_string_lossy().into_owned();
    let (done, outcome) = mpsc::channel();
    let mut started = false;
    let booted = boot_machine_within(disk, Duration::from_secs(900), |line, port| {
        if started || !line.starts_with("reboot: the hostname is") {
            return Ok(());
        }
        started = true;
        let tool = Tool {
            program: bench::cli()?,
            home: dir.join("home"),
            endpoint: Some((
                format!("127.0.0.1:{port}"),
                credentials::admin_path().to_string_lossy().into_owned(),
            )),
            organization: Organization::Run,
        };
        let (done, disk, document, signer) = (
            done.clone(),
            disk.to_owned(),
            document.clone(),
            signer.clone(),
        );
        thread::spawn(move || {
            let fetched = (|| -> std::result::Result<(), String> {
                tool.expect(
                    &["apply", "--signer", &signer, &document.to_string_lossy()],
                    true,
                    "",
                )?;
                tool.expect(&["model", "chat", MODEL], true, "MiB")
            })();
            let _ = tell_monitor(&disk, &["quit"]);
            let _ = done.send(fetched);
        });
        Ok(())
    });
    match (outcome.recv_timeout(Duration::from_secs(15)), booted) {
        (Ok(Ok(())), Ok(_)) => {}
        (Ok(Err(err)), _) => return Err(err.into()),
        (_, Err(err)) => return Err(err),
        (Err(_), Ok(_)) => {
            return Err("the machine powered off before the model was fetched".into());
        }
    }
    println!(
        "xtask: {MODEL}, applied by its document, was fetched by the node; cli model chat \
         said how far the download was, then started the chat"
    );
    Ok(())
}
