// SPDX-License-Identifier: MPL-2.0

//! An old writer must be able to hand an upgrade to its successor.
//! Keep the organization, disk, TPM and credentials fixed. A first boot
//! of the new writer alone cannot exercise that handoff.

use super::{TRIAL_TIMEOUT, history::history_back, records};
use crate::{Result, bench, exec, root, secureboot, work};
use host::endpoint::Endpoint;
use lab::{has, value, wait_until};
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;
use std::{env, fs, thread};
use store::{Key, client::Client};

// Keep the expected measurement independent of what the guest reports.
struct Boot {
    name: String,
    measurement: [u8; 32],
}

impl Boot {
    fn read(path: &Path) -> Result<Self> {
        let image = host::upgrade::read(path)?;
        Ok(Self {
            name: image.name,
            measurement: release::authenticode(&image.boot, attest::sha256)
                .ok_or("cannot measure the stamped boot image")?,
        })
    }
}

pub(super) fn run() -> Result {
    let kept = root().join("target/baseline");
    let old = kept.join("releases/boot/stamped.tar");
    if !old.is_file() {
        return Err("run make baseline on the earlier release first".into());
    }
    let previous = Boot::read(&old)?;
    // A fresh machine for each attempt. Keep the path short enough for
    // the Unix socket that connects QEMU to the virtual TPM.
    let dir = work().join(format!("u{}", std::process::id()));
    fs::create_dir(&dir)?;
    let build = dir.join("build");
    fs::create_dir_all(&build)?;
    let cli = bench::cli()?;
    let ceremony = host::ceremony::Ceremony::new(kept.join("ceremony"));
    // Build the successor from this tree with the baseline's test keys.
    exec(
        Command::new(env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
            .current_dir(root())
            .args(["xtask", "kernel"])
            .env("XTASK_WORK", &build)
            .env("XTASK_RELEASE_CLI", &cli)
            .env("XTASK_CEREMONY", &ceremony.dir),
    )?;
    let new = build.join("releases/boot/stamped.tar");
    let next = Boot::read(&new)?;
    if previous.measurement == next.measurement || previous.name == next.name {
        return Err("give the two distinct images different release versions".into());
    }
    let disk = dir.join("n.img");
    let admin = kept.join("admin.pki");
    // Use the old CLI to put the old release on a fresh disk. Both
    // commands use isolated homes, even when make supplies its own.
    let home = build.join("release-home");
    std::os::unix::fs::symlink(&new, home.join("organizations/run/releases/boot.tar"))?;
    let command = |program: &Path| {
        let mut command = Command::new(program);
        command
            .current_dir(&dir)
            .env("HOME", &home)
            .env(host::variable("HOME"), &home)
            .env_remove(host::variable("ORGANIZATION"))
            .env_remove(host::variable("NODE"))
            .env_remove(host::variable("CREDENTIALS"))
            .env_remove(host::variable("SIGNER"));
        command
    };
    exec(
        command(&kept.join(env!("CLI")))
            .args(["node", "install", "--organization"])
            .arg(&ceremony.dir)
            .arg("--signer")
            .arg(kept.join("admin.signer.pki"))
            .args(["--size", "1024MiB"])
            .arg(&old)
            .arg(&disk),
    )?;
    // The installed disk has only A. Leave a firmware entry for B
    // behind, as a previous installation can. A records its attempt
    // to remove the stray. Staging B then creates or reuses its entry.
    // B needs the record even though the entry now belongs there.
    let (number, start, blocks, guid) = layout::boot_partition(&disk)?;
    let esp = efi::Partition {
        number,
        start,
        blocks,
        uuid: efi::uuid(&guid),
    };
    lab::firmware::enroll_with_entry(
        root(),
        &disk.with_extension("vars"),
        &ceremony.certificate("PK"),
        &ceremony.certificate("KEK"),
        &ceremony.certificate("db"),
        Some(efi::load_option("Slot B", &esp, r"\EFI\NODE\B.EFI")),
    )?;
    // Keep QEMU running through the reboot. The CLI can then follow
    // its original receipt on the same endpoint, just as on a board.
    let (send, receive) = mpsc::channel();
    let mut start = Some((send, command(&cli), command(&cli), [previous, next]));
    let mut checked = false;
    // Use the variables enrolled above. The normal scenario wrapper
    // refreshes them from the current run's unrelated organization.
    lab::boot_machine_through(&disk, &secureboot::code()?, TRIAL_TIMEOUT * 2, |_, port| {
        if let Some((send, mut upgrade, mut verify, releases)) = start.take() {
            let address = format!("127.0.0.1:{port}");
            upgrade.arg("upgrade").arg(&new);
            verify.arg("verify");
            for cmd in [&mut upgrade, &mut verify] {
                cmd.arg("--node")
                    .arg(&address)
                    .arg("--credentials")
                    .arg(&admin);
            }
            let endpoint = Endpoint::address(address, admin.clone());
            thread::spawn(move || {
                let result = check(&endpoint, &releases, upgrade, verify);
                let _ = send.send(result.map_err(|e| e.to_string()));
            });
        }
        if let Ok(result) = receive.try_recv() {
            result?;
            checked = true;
        }
        Ok(())
    })?;
    if !checked {
        receive.recv_timeout(Duration::from_secs(5))??;
    }
    Ok(())
}

fn check(
    endpoint: &Endpoint,
    releases: &[Boot; 2],
    mut upgrade: Command,
    mut verify: Command,
) -> Result {
    // Reuse one endpoint across the reboot. It remembers which installation
    // answered first. Also compare the TPM's verified key across both quotes.
    let boot = |slot: &str, expected: &Boot| -> Result<(Client, Vec<u8>)> {
        let name = &expected.name;
        let mut client = endpoint.connect(Some(TRIAL_TIMEOUT))?;
        history_back(&mut client)?;
        let release = Key::of("boot.Release.v1.state", "booted");
        let selected = Key::of("boot.Slot.v1.state", slot);
        wait_until(
            "the expected committed release",
            Duration::from_secs(30),
            || {
                let image = client.get(&release).map_err(|e| e.to_string())?;
                let entry = client.get(&selected).map_err(|e| e.to_string())?;
                Ok(
                    image.is_some_and(|r| has(String::from_utf8_lossy(&r.spec), "release", name))
                        && entry.is_some_and(|r| {
                            let spec = String::from_utf8_lossy(&r.spec);
                            has(&spec, "booted", "true") && has(&spec, "committed", "true")
                        }),
                )
            },
        )?;
        records::described_and_satisfied(&mut client, Duration::from_secs(20))?;
        let quote = host::trust::attest(endpoint)?;
        if quote.image != Some(expected.measurement) {
            return Err(format!("slot {slot} measured a different boot image").into());
        }
        println!("xtask: slot {slot} booted and committed release {name}, measurement matched");
        Ok((client, quote.key))
    };
    let wear = Key::only("trust.Tpm.v1.state");
    let total = |client: &mut Client| -> Result<u64> {
        let row = client.get(&wear)?.ok_or("the TPM wear record is missing")?;
        Ok(value(String::from_utf8_lossy(&row.spec), "nv-writes-total")
            .ok_or("the TPM lifetime count is missing")?
            .parse()?)
    };
    let (mut first, key_a) = boot("A", &releases[0])?;
    let removal = Key::of("boot.Removed.v1.state", "Boot7E57");
    wait_until(
        "the first boot recorded its attempt to remove the stray slot B entry",
        Duration::from_secs(30),
        || {
            Ok(first
                .get(&removal)
                .map_err(|e| e.to_string())?
                .is_some_and(|row| {
                    let fields = store::Read::of(&row.spec);
                    matches!(fields.get("phase"), Some("removed" | "failed"))
                        && fields.get("label") == Some("Slot B")
                }))
        },
    )?;
    let saved = first.get(&removal)?.ok_or("the removal disappeared")?.spec;
    let phase = store::Read::of(&saved);
    let phase = phase.get("phase").ok_or("missing removal outcome")?;
    println!("xtask: A recorded the stray slot B entry with phase {phase}");
    let before = total(&mut first)?;
    let receipts = first
        .get(&Key::new(
            "history",
            &format!("{}.schema", config::handoff::CHECKPOINT.r#type()),
            config::ONLY,
        ))?
        .is_some();
    drop(first);
    let output = upgrade.output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() {
        return Err(format!(
            "upgrade failed: {text} {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    let id = text
        .lines()
        .find_map(bench::answer_id)
        .ok_or("no upgrade receipt")?;
    let (mut client, key_b) = boot("B", &releases[1])?;
    // Read the new boot's judgment independently of the CLI's exit
    // status. A committed slot alone cannot account for the saved rows.
    store::client::Restored::check(&client.conditions(Some("node"))?)?;
    if !client
        .conditions(Some("api"))?
        .iter()
        .any(|c| c.name == "connected" && c.status)
    {
        return Err("the new slot lacks the API's store-read evidence".into());
    }
    client.types(None)?;
    println!("xtask: B confirmed its API connection and served a fresh catalog");
    if client.get(&removal)?.is_none_or(|row| row.spec != saved) {
        return Err("the clean menu lost the previous boot's removal record".into());
    }
    if phase == "failed" {
        let slot = client
            .get(&Key::of("boot.Slot.v1.state", "B"))?
            .ok_or("the new slot is missing")?;
        if store::Read::of(&slot.spec).get("entry") != Some(&removal.id) {
            return Err("the firmware kept the entry but the new slot did not reuse it".into());
        }
    }
    println!("xtask: B recovered the exact removal record with no new entry to remove");
    if key_a != key_b {
        return Err("the TPM attestation key changed across the upgrade".into());
    }
    let key = Key::of("boot.Upgrade.v1.result", id);
    let answer = client
        .get(&key)?
        .ok_or("the admitted upgrade lost its answer")?;
    let result = String::from_utf8_lossy(&answer.spec);
    if !has(&result, "phase", "done") || !has(&result, "slot", "B") {
        return Err(format!("{key} did not finish on B").into());
    }
    // The action is transient. Its durable history entry should still
    // explain why B ran once that action has gone away.
    let fields = store::Read::of(&answer.spec);
    let cause = fields
        .source()
        .and_then(store::links::key)
        .filter(|k| k.namespace() == "history" && k.r#type == "history.Change.v1.state")
        .ok_or("the completed upgrade has no durable cause")?;
    let request = client.get(&cause)?.ok_or("missing upgrade admission")?;
    let change = store::Read::of(&request.spec);
    let action = format!("boot.Upgrade.v1.action/{id}");
    if change.get("set-aside").is_some() || change.get("intent") != Some(action.as_str()) {
        return Err("the outcome points to a different or unproven admission".into());
    }
    println!(
        "xtask: the completed result traces to its own admission at change {}",
        cause.id
    );
    if receipts {
        checkpointed(&mut client, &key, &answer.spec)?;
    } else {
        println!("xtask: the baseline declares no upgrade receipts, checked restoration only");
    }
    // History checkpoints a Booted frame on every new boot. The saved
    // total can appear before trust publishes that write. Wait for the
    // increase so neither a stale row nor a reset to one passes the test.
    wait_until(
        "the lifetime count includes the new boot's TPM checkpoint",
        Duration::from_secs(30),
        || {
            total(&mut client)
                .map(|n| n > before)
                .map_err(|e| e.to_string())
        },
    )?;
    let after = total(&mut client)?;
    exec(&mut verify)?;
    println!(
        "xtask: {key} done on B, recovery confirmed, same attestation key, TPM lifetime writes {before} to {after}, attestation passed"
    );
    client.shutdown()?;
    Ok(())
}

/// Follow the actual checkpoint through the saved records tree. A later
/// orderly shutdown could otherwise conceal a missing pre-reboot checkpoint.
fn checkpointed(client: &mut Client, key: &Key, final_spec: &[u8]) -> Result {
    let answer = store::Read::of(final_spec);
    for record in client.list(&store::Collection::of("history.Change.v1.state"))? {
        let change = store::Read::of(&record.spec);
        if change.get("checkpointed").is_none() || change.get("set-aside").is_some() {
            continue;
        }
        let raw = |client: &mut Client, hash: &str| -> Result<String> {
            Ok(String::from_utf8(super::history::raw(client, hash)?)?)
        };
        let text = raw(
            client,
            change.get("hash").ok_or("checkpoint has no change hash")?,
        )?;
        let Some(tree) = text.lines().find_map(|l| l.strip_prefix("records ")) else {
            continue;
        };
        let records = raw(client, tree)?;
        let address = key.to_string();
        let Some((blob, _)) = records
            .lines()
            .filter_map(|l| l.split_once(' '))
            .find(|(_, name)| *name == address)
        else {
            continue;
        };
        let body = raw(client, blob)?;
        let saved = store::Read::of(
            body.strip_prefix("blob\n")
                .ok_or("missing saved result")?
                .as_bytes(),
        );
        if saved.get("phase") == Some("running")
            && saved.get("step") == Some("rebooting")
            && ["slot", "release", "measurement", "transfer"]
                .iter()
                .all(|field| answer.get(field).is_some() && answer.get(field) == saved.get(field))
        {
            println!(
                "xtask: change {} checkpointed the exact upgrade result before reboot",
                record.key.id
            );
            return Ok(());
        }
    }
    Err("the outgoing release did not checkpoint this trial".into())
}
