// SPDX-License-Identifier: MPL-2.0

//! Check membership, rollout and recovery across cooperating
//! machines.

use super::keys::{fork_ceremony, tool_in};
use crate::image::Image;
use crate::kernel::variables;
use crate::scenarios::{AFTER_BOOT, TRIAL_TIMEOUT, over_apid, ready_over_apid, test_disk};
use crate::{Result, bench, credentials, models, secureboot, shipping, work};
use lab::{LABEL, has, holds, machine, value, wait_until};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Start two nodes from one ceremony. Each forwards its API to
/// a free port on the host, which QEMU's network shows them as 10.0.2.2.
/// The host reads each one's attestation key, applies both Member
/// documents to both, signed, and each comes to see the other affirming,
/// with `cluster/appraising`; a Member for B with another key on A makes
/// B contraindicated and quarantined there, while A goes on appraising;
/// an unsigned Member is refused; and with B stopped, A sees B as none
/// and stays appraising and ready (the stress test's T2). Ready needs time from a public
/// server, so it needs the network.
pub(super) fn cluster() -> Result {
    let a = test_disk(&work().join("cluster-a-disk.img"), Image::Boot)?;
    let b = test_disk(&work().join("cluster-b-disk.img"), Image::Boot)?;
    // B's identity, as its installer wrote it, before its first boot
    // encrypts the partition: the host speaks as B to check what A lets a
    // member do.
    let (pki, _) = layout::node_partitions(&b, 1 << 20)?;
    let identity = pki::Node::decode(&pki).ok_or("B's disk holds no identity")?;
    let as_b = pki::Credentials {
        ca: credentials::admin()?.ca,
        certificate: identity.server,
        key: identity.server_key,
    };
    // cli, as an organization runs it, that knows the boot release.
    let dir = work().join("cluster");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    let home = fork_ceremony(&dir, "cluster")?;
    let releases = home.join("organizations/cluster/releases");
    fs::create_dir_all(&releases)?;
    fs::copy(Image::Boot.release(true), releases.join("boot.tar"))?;
    let admin = Admin {
        cli: bench::cli()?,
        home,
        signer: credentials::signer_path(),
    };
    // A second link on a segment of their own, eth1 on each, as two
    // servers on one switch: where multicast DNS reaches across.
    machine::segment::write(&[&a, &b], &work().join("segment"))?;
    nodes(&[("a", &a), ("b", &b)], |port| {
        cluster_checks(port["a"], port["b"], &admin, &as_b)
    })?;
    println!(
        "xtask: B heard A over multicast DNS and cli admitted it; each saw the other \
         affirming, by the release its stamp names; B, as a member, read what its document lists on A and was refused the \
         rest; an envelope sent to A reached B by A's courier, each applied it in its turn and held the other's TPM-vouched result; a wrong key showed contraindicated and quarantined, and B was refused \
         everything then; an unsigned Member was refused, and a stopped node showed none"
    );
    Ok(())
}

/// cli as the cluster scenario's organization runs it.
struct Admin {
    cli: PathBuf,
    home: PathBuf,
    signer: PathBuf,
}

/// The second boot image: QEMU's, from a board file that differs only by
/// a comment, so its image's hash differs and nothing else does.
pub(super) const UPGRADE_BOARD: &str = "qemu-upgrade";

/// Cluster upgrade (the stress test's T3, S2): two clustered nodes of the
/// boot image, each affirming the other; A is upgraded to a second image
/// and commits; each then sees the other contraindicated, for an image it
/// doesn't vouch for, but never quarantined, and both stay appraising and
/// ready; B is upgraded too, and both affirm each other again.
pub(super) fn cluster_upgrade() -> Result {
    let release = Image::Board(UPGRADE_BOARD).release(true);
    let a = test_disk(&work().join("cluster-upgrade-a-disk.img"), Image::Boot)?;
    let b = test_disk(&work().join("cluster-upgrade-b-disk.img"), Image::Boot)?;
    let admin = cluster_admin("cluster-upgrade")?;
    machine::segment::write(&[&a, &b], &work().join("upgrade-segment"))?;
    nodes(&[("a", &a), ("b", &b)], |port| {
        form_cluster(&[port["a"], port["b"]], &admin, "r:network.Hostname")?;
        upgraded_cluster(port["a"], port["b"], &release)
    })?;
    println!(
        "xtask: two nodes clustered by admit, one upgraded: it committed, each kept affirming \
         the other on its own release by the organization's stamp, both appraising and ready; \
         once both were upgraded, they still affirmed each other"
    );
    Ok(())
}

/// Cluster rollout: two clustered nodes of the boot image; the second
/// image's release is staged on A alone. An upgrade naming only B leaves A
/// alone; then one naming a release for each, applied to each: B, which
/// hasn't got it, fetches it from A as held files (`boot.File.v1.state`)
/// and stages it, and each boots it, commits, and says so on the boot
/// after, its persisted answer `phase=done`.
pub(super) fn cluster_rollout() -> Result {
    let release = Image::Board(UPGRADE_BOARD).release(true);
    let a = test_disk(&work().join("cluster-rollout-a-disk.img"), Image::Boot)?;
    let b = test_disk(&work().join("cluster-rollout-b-disk.img"), Image::Boot)?;
    let admin = cluster_admin("cluster-rollout")?;
    machine::segment::write(&[&a, &b], &work().join("rollout-segment"))?;
    nodes(&[("a", &a), ("b", &b)], |port| {
        form_cluster(&[port["a"], port["b"]], &admin, "r:network.Hostname")?;
        rolled_out(port["a"], port["b"], &release)
    })?;
    println!(
        "xtask: two nodes clustered by admit, a release staged on one: an upgrade not naming \
         it left it alone; one naming a release for each had the other fetch it from the first \
         as held files, and each booted it, committed and answered done after its reboot"
    );
    Ok(())
}

/// An upgrade across a cluster, as a person rolls one out: two nodes of
/// the boot image, formed by admit; a second release of the same image,
/// filed by the organization and staged on the first; then one signed
/// envelope, `upgrade: board=boot: <release>`, in waves of one with a
/// soak, applied with the CLI through the first node. Each node boots the
/// release and commits it, one wave after the other, so one node always
/// answers while the other upgrades.
pub(super) fn envelope_upgrade() -> Result {
    // The second release: the boot image again, for the same board and
    // organization, with a note of its own in its initramfs, built in a
    // work folder of its own (the organization's is `cluster_admin`'s).
    let next = work().join("envelope-next");
    // The nodes first, of the boot image as it is: the second release's
    // build shares the kernel's build folder, and leaves its own there.
    let a = test_disk(&work().join("envelope-upgrade-a-disk.img"), Image::Boot)?;
    let b = test_disk(&work().join("envelope-upgrade-b-disk.img"), Image::Boot)?;
    let first = host::upgrade::read(&Image::Boot.release(true))?;
    let staged = shipping::next(Image::Boot, &next, "the second release of the boot image")?;
    let admin = cluster_admin("envelope-upgrade")?;
    fs::copy(
        &staged,
        admin.home.join("organizations/cluster/releases/next.tar"),
    )?;
    let release = host::upgrade::read(&staged)?;
    // Known by its image's release hash, which its stamp names: the two
    // releases share a name, as builds of one commit do.
    let image = |release: &release::layout::Release| -> std::result::Result<String, String> {
        let manifest = release::Manifest::read(&String::from_utf8_lossy(&release.manifest))?;
        manifest
            .images
            .first()
            .map(|image| release::hex(&image.hash))
            .ok_or_else(|| "a release's manifest names no image".to_owned())
    };
    if image(&release)? == image(&first)? {
        return Err("the second release is the same image as the first".into());
    }
    // As the firmware measures it when it boots: the signed image's
    // Authenticode hash, which the booted slot publishes.
    let name = format!("sha256:{}", secureboot::authenticode(&release.boot)?);
    machine::segment::write(&[&a, &b], &work().join("envelope-segment"))?;
    nodes(&[("a", &a), ("b", &b)], |port| {
        form_cluster(&[port["a"], port["b"]], &admin, "r:network.Hostname")?;
        enveloped_upgrade(port["a"], port["b"], &admin, &name)
    })?;
    println!(
        "xtask: two nodes clustered by admit took a second release of their image from one \
         signed envelope, in waves of one: each booted it and committed, one after the other, \
         and one always answered"
    );
    Ok(())
}

fn enveloped_upgrade(
    a: u16,
    b: u16,
    admin: &Admin,
    release: &str,
) -> std::result::Result<(), String> {
    let client = |port: u16| over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string());
    let tool = |args: &[&str]| -> std::result::Result<String, String> {
        let (ok, said) = tool_in(&admin.cli, &admin.home, "cluster", args)?;
        if ok {
            Ok(said)
        } else {
            Err(format!(
                concat!(env!("CLI"), " {} failed: {}"),
                args.join(" "),
                said
            ))
        }
    };
    // Staged on one member as the person would, so the other fetches it.
    tool(&["stage", "next.tar", "--node", &format!("127.0.0.1:{a}")])?;
    let envelopes = admin.home.join("envelopes");
    fs::create_dir_all(&envelopes).map_err(|err| err.to_string())?;
    fs::write(
        envelopes.join("roll.yaml"),
        // An upgrade names its members itself, by board: no audience.
        "waves:\n  size: 1\n  soak: 30s\nupgrade:\n  board=boot: next.tar\n",
    )
    .map_err(|err| err.to_string())?;
    let (via_a, via_b) = (
        format!("192.168.77.1:50000=127.0.0.1:{a}"),
        format!("192.168.77.2:50000=127.0.0.1:{b}"),
    );
    // An upgrade is an intent: its envelope's signer holds x for it, as
    // the organization makes one.
    let signer = admin.home.join("rollout.signer.pki").display().to_string();
    tool(&[
        "organization",
        "signer",
        "--permit",
        "w,x:boot.Upgrade",
        "rollout",
        &signer,
    ])?;
    tool(&[
        "apply",
        "roll",
        "--node",
        &format!("127.0.0.1:{a}"),
        "--signer",
        &signer,
        "--yes",
        "--via",
        &via_a,
        "--via",
        &via_b,
    ])?;
    // Each boots the release and commits it; never both away at once.
    let booted = |port: u16| -> Option<bool> {
        let mut client = client(port).ok()?;
        let slots = client
            .list(&store::Collection::new("boot", "boot.Slot.v1.state"))
            .ok()?;
        Some(slots.iter().any(|slot| {
            let spec = String::from_utf8_lossy(&slot.spec);
            has(&spec, "booted", "true") && has(&spec, "measured", release)
        }))
    };
    let mut done = [false, false];
    let mut both_away = 0;
    let mut last: Option<[Option<bool>; 2]> = None;
    wait_until(
        "each node to boot the second release, one wave after the other",
        Duration::from_secs(900),
        || {
            let now = [booted(a), booted(b)];
            // Each change said as it happens, so a run that hangs shows
            // how far each node got.
            if Some(now) != last {
                println!(
                    "[{}] xtask: the second release booted: a {:?}, b {:?}",
                    LABEL.get(),
                    now[0],
                    now[1]
                );
                last = Some(now);
            }
            if now.iter().all(Option::is_none) {
                both_away += 1;
            }
            for (n, seen) in now.iter().enumerate() {
                if *seen == Some(true) {
                    done[n] = true;
                }
            }
            Ok(done == [true, true])
        },
    )
    .map_err(|err| {
        // Where each stands: its trial, and the envelope as it passed on.
        let read = |port: u16, namespace: &str, r#type: &str| -> String {
            client(port)
                .and_then(|mut client| {
                    client
                        .list(&store::Collection::new(namespace, r#type))
                        .map_err(|err| err.to_string())
                })
                .map(|records| {
                    records
                        .iter()
                        .map(|r| format!("{}: {}", r.key.id, String::from_utf8_lossy(&r.spec)))
                        .collect::<Vec<_>>()
                        .join("; ")
                })
                .unwrap_or_else(|err| err)
        };
        let stands: Vec<String> = [("a", a), ("b", b)]
            .iter()
            .map(|(name, port)| {
                // The boot plugin itself, which a trial waits on: how it
                // runs, and its last words, a panic among them.
                let program = client(*port)
                    .ok()
                    .and_then(|mut client| {
                        client
                            .get(&store::Key::new("node", "node.Program.v1.state", "boot"))
                            .ok()
                            .flatten()
                    })
                    .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
                    .unwrap_or_default();
                let logs: String = client(*port)
                    .and_then(|mut client| {
                        client.logs(Some("boot"), 40).map_err(|err| err.to_string())
                    })
                    .map(|entries| {
                        entries
                            .iter()
                            .map(|entry| entry.text.clone())
                            .collect::<Vec<_>>()
                            .join(" | ")
                    })
                    .unwrap_or_else(|err| err);
                // And whether the saved config came back, and if not, why,
                // in config's and state's words.
                let refused: String = ["config", "state"]
                    .iter()
                    .filter_map(|program| {
                        client(*port)
                            .ok()?
                            .logs(Some(program), 200)
                            .ok()
                    })
                    .flatten()
                    .map(|entry| entry.text)
                    .filter(|text| {
                        text.contains("saved config was refused")
                            || text.contains("was passed over")
                            || text.contains("took none")
                    })
                    .collect::<Vec<_>>()
                    .join(" | ");
                format!(
                    "{name}: slots [{}], booted release [{}], trial [{}], envelope [{}], saved [{}], refused [{refused}], boot program [{program}], boot's logs [{logs}]",
                    read(*port, "boot", "boot.Slot.v1.state"),
                    read(*port, "boot", "boot.Release.v1.state"),
                    read(*port, "boot", "boot.Try.v1.state"),
                    read(*port, "config", "config.Envelope.v1.state"),
                    read(*port, "config", "config.Saved.v1.state")
                )
            })
            .collect();
        format!(
            "{err}: booted the second release: {done:?}; {}",
            stands.join("; ")
        )
    })?;
    // Polled every quarter second: a moment both answer nothing is a
    // reboot each, at once, which waves of one never do.
    if both_away > 8 {
        return Err(format!(
            "both nodes were away at once for {both_away} polls: the waves didn't hold"
        ));
    }
    println!(
        "[{}] xtask: both booted the second release; shutting them down",
        LABEL.get()
    );
    for port in [a, b] {
        client(port)?
            .shutdown()
            .map_err(|err| format!("shutting {port} down over api: {err}"))?;
    }
    Ok(())
}

fn rolled_out(a: u16, b: u16, release: &Path) -> std::result::Result<(), String> {
    let client = |port: u16| over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string());
    let spec = |port: u16, key: &store::Key| -> String {
        client(port)
            .ok()
            .and_then(|mut client| client.get(key).ok().flatten())
            .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
            .unwrap_or_default()
    };
    let hash = bench::stage(a, release)?;
    // A serves what it staged: its image and what came beside it.
    wait_until(
        "A to serve the release it staged",
        Duration::from_secs(120),
        || {
            let Ok(mut client) = client(a) else {
                return Ok(false);
            };
            let parts: Vec<String> = client
                .list(&store::Collection::new("boot", "boot.File.v1.state"))
                .map_err(|err| err.to_string())?
                .iter()
                .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
                .filter(|spec| has(spec, "release", &hash))
                .collect();
            Ok(["image", "shown"]
                .iter()
                .all(|part| parts.iter().any(|spec| has(spec, "part", part))))
        },
    )?;
    let ask = |port: u16, lines: &[String]| -> std::result::Result<String, String> {
        let mut document =
            "api:\n  namespace: boot\n  kind: Upgrade\n  version: v1\n  facet: action\nspec:\n  releases:\n"
                .to_owned();
        for line in lines {
            document += &format!("    - {line}\n");
        }
        let before: Vec<String> = client(port)?
            .list(&store::Collection::new("boot", "boot.Upgrade.v1.result"))
            .map_err(|err| err.to_string())?
            .into_iter()
            .map(|r| r.key.id)
            .collect();
        match client(port)?.apply(&document) {
            Ok((true, _)) => {}
            other => return Err(format!("asking for the upgrade got {other:?}")),
        }
        client(port)?
            .list(&store::Collection::new("boot", "boot.Upgrade.v1.result"))
            .map_err(|err| err.to_string())?
            .into_iter()
            .map(|r| r.key.id)
            .find(|id| !before.contains(id))
            .ok_or_else(|| "the upgrade gave no answer".to_owned())
    };
    let answered = |port: u16, id: &str, phase: &str, wait: Duration| {
        let key = store::Key::new("boot", "boot.Upgrade.v1.result", id);
        let wanted = format!("phase={phase}");
        wait_until(&format!("the upgrade {id} to answer {phase}"), wait, || {
            let said = spec(port, &key);
            if has(&said, "phase", "failed") {
                return Err(format!("it failed: {said}"));
            }
            Ok(holds(&said, &wanted))
        })
        .map_err(|err| format!("{err}; it says: {}", spec(port, &key)))
    };
    // Not named: left alone.
    let id = ask(a, &[format!("node-b={hash}")])?;
    answered(a, &id, "done", Duration::from_secs(30))?;
    if !has(
        spec(a, &store::Key::new("boot", "boot.Upgrade.v1.result", &id)),
        "why",
        "node-a isn't named",
    ) {
        return Err("A, not named, didn't say so".to_owned());
    }
    let both = [format!("node-a={hash}"), format!("node-b={hash}")];
    for (name, port) in [("B", b), ("A", a)] {
        let id = ask(port, &both)?;
        answered(port, &id, "done", TRIAL_TIMEOUT * 4).map_err(|err| format!("{name}: {err}"))?;
        let slot = spec(port, &store::Key::new("boot", "boot.Slot.v1.state", "B"));
        if !(has(&slot, "committed", "true") && has(&slot, "booted", "true")) {
            return Err(format!("{name} answered done, but its slot B says: {slot}"));
        }
    }
    for port in [a, b] {
        client(port)?
            .shutdown()
            .map_err(|err| format!("shutting {port} down over api: {err}"))?;
    }
    Ok(())
}

/// The organization a person forms a cluster from, for the scenario
/// `name`: the run's ceremony forked to an organization of its own in a
/// home of its own, which knows the boot release, and the CLI built.
fn cluster_admin(name: &str) -> std::result::Result<Admin, String> {
    let dir = work().join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let home = fork_ceremony(&dir, "cluster").map_err(|err| err.to_string())?;
    let releases = home.join("organizations/cluster/releases");
    fs::create_dir_all(&releases).map_err(|err| err.to_string())?;
    fs::copy(Image::Boot.release(true), releases.join("boot.tar"))
        .map_err(|err| err.to_string())?;
    Ok(Admin {
        cli: bench::cli()?,
        home,
        signer: credentials::signer_path(),
    })
}

/// A cluster formed the one way a person forms one: each node, `node-a`,
/// `node-b` and on, announced on the segment they share (eth1,
/// 192.168.77.N, its hostname and a `_node._tcp` service), then the first
/// admits each other in turn with the CLI (`cluster admit`, reaching every
/// node through its forwarded port), granting `permit`; and every member
/// affirms every other.
fn form_cluster(ports: &[u16], admin: &Admin, permit: &str) -> std::result::Result<(), String> {
    let client = |port: u16| over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string());
    let name = |n: usize| format!("node-{}", (b'a' + n as u8) as char);
    for (n, &port) in ports.iter().enumerate() {
        ready_over_apid(port)?;
        let announced = format!(
            "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: eth1\n  up: true\n---\napi:\n  namespace: network\n  kind: Address\n  version: v1\n  facet: configuration\nspec:\n  name: segment\n  link: eth1\n  address: 192.168.77.{}/24\n---\napi:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\nspec:\n  hostname: {}\n  announce: true\n---\napi:\n  namespace: network\n  kind: Service\n  version: v1\n  facet: configuration\nspec:\n  name: {}\n  type: _node._tcp\n  port: 50000\n",
            n + 1,
            name(n),
            name(n)
        );
        match client(port)?.apply(&announced) {
            Ok((true, _)) => {}
            other => return Err(format!("announcing {} got {other:?}", name(n))),
        }
    }
    let first = ports[0];
    let via = |n: usize| format!("192.168.77.{}:50000=127.0.0.1:{}", n + 1, ports[n]);
    for newcomer in 1..ports.len() {
        let wanted = name(newcomer).to_owned();
        let mut id = None;
        wait_until(
            &format!("{} to hear {} as a candidate", name(0), name(newcomer)),
            Duration::from_secs(180),
            || {
                id = client(first)?
                    .list(&store::Collection::new(
                        "cluster",
                        "cluster.Candidate.v1.state",
                    ))
                    .map_err(|err| format!("listing candidates: {err}"))?
                    .into_iter()
                    .find(|record| {
                        let spec = String::from_utf8_lossy(&record.spec);
                        has(&spec, "name", &wanted) && has(&spec, "tier", "affirming")
                    })
                    .map(|record| record.key.id);
                Ok(id.is_some())
            },
        )
        .map_err(|err| {
            // What it did hear, to tell a quiet segment from a candidate
            // that doesn't affirm.
            let seen = |r#type: &str, namespace: &str| -> String {
                client(first)
                    .and_then(|mut client| {
                        client
                            .list(&store::Collection::new(namespace, r#type))
                            .map_err(|err| err.to_string())
                    })
                    .map(|records| {
                        records
                            .iter()
                            .map(|r| format!("{}: {}", r.key.id, String::from_utf8_lossy(&r.spec)))
                            .collect::<Vec<_>>()
                            .join("; ")
                    })
                    .unwrap_or_else(|err| err)
            };
            format!(
                "{err}; it heard services [{}] and lists candidates [{}]",
                seen("network.Service.v1.state", "network"),
                seen("cluster.Candidate.v1.state", "cluster")
            )
        })?;
        let id = id.unwrap_or_default();
        let (endpoint, signer) = (
            format!("127.0.0.1:{first}"),
            admin.signer.display().to_string(),
        );
        let vias: Vec<String> = (0..=newcomer).map(via).collect();
        let mut args = vec![
            "cluster", "admit", "--node", &endpoint, "--signer", &signer, "--yes", "--permit",
            permit,
        ];
        for via in &vias {
            args.extend(["--via", via.as_str()]);
        }
        args.push(&id);
        let (admitted, said) = tool_in(&admin.cli, &admin.home, "cluster", &args)?;
        if !admitted {
            return Err(format!(
                concat!(env!("CLI"), " cluster admit {} failed: {}"),
                name(newcomer),
                said
            ));
        }
    }
    let affirms = |port: u16, other: &str| -> std::result::Result<bool, String> {
        Ok(client(port)?
            .get(&store::Key::new(
                "cluster",
                "cluster.Member.v1.state",
                other,
            ))
            .map_err(|err| err.to_string())?
            .is_some_and(|r| has(String::from_utf8_lossy(&r.spec), "tier", "affirming")))
    };
    wait_until(
        "every member to affirm every other",
        Duration::from_secs(180),
        || {
            for (n, &port) in ports.iter().enumerate() {
                for other in (0..ports.len()).filter(|&other| other != n) {
                    if !affirms(port, &name(other))? {
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        },
    )
    .map_err(|err| err.to_string())
}

fn upgraded_cluster(a: u16, b: u16, release: &Path) -> std::result::Result<(), String> {
    for port in [a, b] {
        ready_over_apid(port)?;
    }
    let client = |port: u16| over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string());
    let shows = |port: u16, name: &str, lines: &[&str]| -> std::result::Result<bool, String> {
        let Ok(mut client) = client(port) else {
            return Ok(false);
        };
        let found = client
            .get(&store::Key::new("cluster", "cluster.Member.v1.state", name))
            .map_err(|err| format!("reading member {name}: {err}"))?
            .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
            .unwrap_or_default();
        Ok(lines.iter().all(|wanted| holds(&found, wanted)))
    };
    let holds = |port: u16, namespace: &str, name: &str| -> std::result::Result<bool, String> {
        let Ok(mut client) = client(port) else {
            return Ok(false);
        };
        Ok(client
            .conditions(Some(namespace))
            .map_err(|err| err.to_string())?
            .iter()
            .any(|c| c.name == name && c.status))
    };
    let steady = |port: u16| -> std::result::Result<bool, String> {
        Ok(holds(port, "cluster", "appraising")? && holds(port, "node", "ready")?)
    };
    let affirming = || -> std::result::Result<bool, String> {
        Ok(
            shows(a, "node-b", &["tier=affirming", "quarantined=false"])?
                && shows(b, "node-a", &["tier=affirming", "quarantined=false"])?,
        )
    };
    wait_until(
        "each node to affirm the other",
        Duration::from_secs(180),
        affirming,
    )?;
    let upgrade = |port: u16| -> std::result::Result<(), String> {
        bench::send(port, release)?;
        let slot = store::Key::new("boot", "boot.Slot.v1.state", "B");
        wait_until("the upgrade to commit", TRIAL_TIMEOUT * 2, || {
            let Ok(mut client) = client(port) else {
                return Ok(false);
            };
            Ok(client.get(&slot).ok().flatten().is_some_and(|r| {
                let spec = String::from_utf8_lossy(&r.spec).into_owned();
                has(&spec, "committed", "true") && has(&spec, "booted", "true")
            }))
        })
    };
    upgrade(a)?;
    // Each on a different release, both stamped by the organization: each
    // vouches for the other's by its stamp, so they keep affirming, and
    // both stay appraising and ready.
    wait_until(
        "each node to affirm the other across the two releases, both steady",
        Duration::from_secs(180),
        || Ok(affirming()? && steady(a)? && steady(b)?),
    )?;
    upgrade(b)?;
    wait_until(
        "each node to affirm the other again",
        Duration::from_secs(180),
        affirming,
    )?;
    for port in [a, b] {
        client(port)?
            .shutdown()
            .map_err(|err| format!("shutting {port} down over api: {err}"))?;
    }
    Ok(())
}

/// Boots each of `disks`, by name, side by side, on the lab's bench, and
/// runs `checks` with each one's api port on the host once all have
/// started; `checks` powers them off.
fn nodes(
    disks: &[(&'static str, &Path)],
    checks: impl FnOnce(
        &std::collections::BTreeMap<&'static str, u16>,
    ) -> std::result::Result<(), String>,
) -> Result {
    for &(_, disk) in disks {
        variables(disk)?;
    }
    lab::nodes(disks, &secureboot::code()?, CLUSTER_TIMEOUT, checks)
}

/// Fetching from members: three nodes, only A with the test model on its
/// models partition. B and C are each given the model's document with no
/// url, so only the cluster can give them the file: each fetches it from
/// the members that hold it, every chunk checked, loads it, and then holds
/// it for the others.
pub(super) fn member_fetch() -> Result {
    let a = test_disk(&work().join("member-fetch-a-disk.img"), Image::Boot)?;
    let b = test_disk(&work().join("member-fetch-b-disk.img"), Image::Boot)?;
    let c = test_disk(&work().join("member-fetch-c-disk.img"), Image::Boot)?;
    // B's and C's models partitions empty: an index naming nothing.
    for disk in [&b, &c] {
        layout::write_models(disk, &vec![0; 2 * ::models::SLOT])?;
    }
    let admin = cluster_admin("member-fetch")?;
    machine::segment::write(&[&a, &b, &c], &work().join("fetch-segment"))?;
    nodes(&[("a", &a), ("b", &b), ("c", &c)], |port| {
        member_fetch_checks(port, &admin)
    })?;
    println!(
        "xtask: two nodes without the model fetched it from the cluster's members, with no url, \
         checked it and loaded it"
    );
    Ok(())
}

/// `member_fetch`'s checks, with each node's api port by name; powers them
/// off at the end.
fn member_fetch_checks(
    port: &std::collections::BTreeMap<&'static str, u16>,
    admin: &Admin,
) -> std::result::Result<(), String> {
    let client = |at: u16| over_apid(at, Some(AFTER_BOOT)).map_err(|err| err.to_string());
    // Formed as a person forms one, each member granted the files the
    // others hold.
    form_cluster(
        &[port["a"], port["b"], port["c"]],
        admin,
        "r:inference.File",
    )?;
    let sha256 = models::ready()
        .and_then(|gguf| models::sha256(&gguf))
        .map_err(|err| format!("the test model: {err}"))?;
    let model = format!(
        "api:\n  namespace: inference\n  kind: Model\n  version: v1\n  facet: configuration\nspec:\n  name: stories\n  sha256: {sha256}\n"
    );
    for name in ["b", "c"] {
        match client(port[name])?.apply(&model) {
            Ok((true, _)) => {}
            other => return Err(format!("applying the model on {name} got {other:?}")),
        }
    }
    let state = |at: u16, r#type: &str, id: &str| -> std::result::Result<String, String> {
        Ok(client(at)?
            .get(&store::Key::new("inference", r#type, id))
            .map_err(|err| format!("reading {type}/{id}: {err}", type = r#type))?
            .map(|record| String::from_utf8_lossy(&record.spec).into_owned())
            .unwrap_or_default())
    };
    wait_until(
        "B and C to load the model fetched from the cluster",
        Duration::from_secs(600),
        || {
            for name in ["b", "c"] {
                let model = state(port[name], "inference.Model.v1.state", "stories")?;
                if has(&model, "phase", "failed") {
                    return Err(format!("node {name}'s model failed: {model:?}"));
                }
                if !has(&model, "phase", "loaded") {
                    return Ok(false);
                }
            }
            Ok(true)
        },
    )?;
    for name in ["b", "c"] {
        let file = state(port[name], "inference.File.v1.state", &sha256)?;
        if file.is_empty() {
            return Err(format!(
                "node {name} lists no file {sha256} after loading it"
            ));
        }
    }
    for (name, &at) in port {
        client(at)?
            .shutdown()
            .map_err(|err| format!("shutting {name} down over api: {err}"))?;
    }
    Ok(())
}

/// `key`, a key in hex, with its last digit changed: well formed, and no
/// one's.
fn stranger_key(key: &str) -> String {
    let (head, last) = key.split_at(key.len() - 1);
    format!("{head}{}", if last == "0" { "1" } else { "0" })
}

/// How long a cluster's nodes may run, all at once, before they power
/// off: long enough for a rollout's waves, each a boot and a soak.
const CLUSTER_TIMEOUT: Duration = Duration::from_secs(1800);

/// Discovery, before the nodes are members: each gets eth1 on the segment
/// they share (`machine::segment`), its hostname announced and the API
/// announced as a `_node._tcp` service; B then hears A's service over
/// multicast DNS, at A's segment address, and lists A as a candidate,
/// attested, affirming, with A's own key and its Member document drafted.
fn discovery(
    a: u16,
    b: u16,
    key_a: &str,
    apply: &dyn Fn(u16, &str) -> std::result::Result<(), String>,
) -> std::result::Result<(), String> {
    let segment = |name: &str, address: &str| {
        format!(
            "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: eth1\n  up: true\n---\napi:\n  namespace: network\n  kind: Address\n  version: v1\n  facet: configuration\nspec:\n  name: segment\n  link: eth1\n  address: {address}/24\n---\napi:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\nspec:\n  hostname: {name}\n  announce: true\n---\napi:\n  namespace: network\n  kind: Service\n  version: v1\n  facet: configuration\nspec:\n  name: {name}\n  type: _node._tcp\n  port: 50000\n"
        )
    };
    apply(a, &segment("node-a", "192.168.77.1"))?;
    apply(b, &segment("node-b", "192.168.77.2"))?;
    let read = |port: u16,
                namespace: &str,
                r#type: &str,
                id: &str|
     -> std::result::Result<String, String> {
        Ok(over_apid(port, Some(AFTER_BOOT))
            .map_err(|err| err.to_string())?
            .get(&store::Key::new(namespace, r#type, id))
            .map_err(|err| format!("reading {type}/{id}: {err}", type = r#type))?
            .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
            .unwrap_or_default())
    };
    wait_until(
        "B to hear A's service over multicast DNS",
        Duration::from_secs(120),
        || {
            let heard = read(
                b,
                "network",
                "network.Service.v1.state",
                "node-a._node._tcp",
            )?;
            Ok(has(&heard, "address", "192.168.77.1"))
        },
    )?;
    wait_until(
        "B to list A as a candidate, affirming, with A's key",
        Duration::from_secs(180),
        || {
            let candidates = over_apid(b, Some(AFTER_BOOT))
                .map_err(|err| err.to_string())?
                .list(&store::Collection::new(
                    "cluster",
                    "cluster.Candidate.v1.state",
                ))
                .map_err(|err| format!("listing candidates: {err}"))?;
            Ok(candidates.iter().any(|record| {
                let spec = String::from_utf8_lossy(&record.spec);
                has(&spec, "tier", "affirming")
                    && has(&spec, "name", "node-a")
                    && has(&spec, "address", "192.168.77.1:50000")
                    && has(&spec, "key", key_a)
                    && value(&spec, "document").is_some_and(|d| d.contains("  kind: Member"))
            }))
        },
    )
}

/// The cluster's checks, with node A's api at `a` and B's at `b` on the
/// An envelope across the cluster: each member's document, as admit
/// applied it, grants the other what the cluster needs for carrying
/// envelopes and reading results; the host sends A an
/// envelope for every member, one at a time; A's courier carries it to B;
/// each applies in its turn, and each holds the other's result, vouched
/// for by the other's TPM, ready.
fn cluster_envelope(a: u16, b: u16) -> std::result::Result<(), String> {
    let client = |port: u16| over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string());
    let content = "api:\n  namespace: network\n  kind: Service\n  version: v1\n  facet: configuration\nspec:\n  name: carried\n  type: _carried._tcp\n  port: 1234\n";
    let header = envelope::Header {
        name: "carried".to_owned(),
        serial: 1,
        parents: Vec::new(),
        members: None,
        except: Vec::new(),
        content: envelope::Digest::of(content.as_bytes()),
        waves: Some(1),
        soak: "5s".to_owned(),
        signer: "test".to_owned(),
    };
    let signer = credentials::signer().map_err(|err| err.to_string())?;
    let text = header.encode();
    let signature = host::sign::ecdsa(&signer.key, text.as_bytes())?;
    match client(a)?.apply_envelope(&text, content, &signature, &signer.certificate) {
        Ok((true, _)) => {}
        Ok((false, verdicts)) => {
            // Waiting its turn is taken too: it's kept until B is ready.
            let why: Vec<String> = verdicts.into_iter().filter_map(|v| v.rejection).collect();
            if !why.iter().all(|w| w.contains("waiting")) {
                return Err(format!("A refused the envelope: {}", why.join("; ")));
            }
        }
        Err(err) => return Err(format!("sending A the envelope: {err}")),
    }
    let spec = |port: u16,
                namespace: &str,
                r#type: &str,
                id: &str|
     -> std::result::Result<String, String> {
        Ok(client(port)?
            .get(&store::Key::new(namespace, r#type, id))
            .map_err(|err| err.to_string())?
            .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
            .unwrap_or_default())
    };
    let waited = wait_until(
        "each member to apply the envelope in its turn, and hold the other's result, ready",
        Duration::from_secs(300),
        || {
            let ready = |port: u16, other: &str| -> std::result::Result<bool, String> {
                let head = spec(port, "config", "config.Envelope.v1.state", "carried")?;
                let result = spec(
                    port,
                    "cluster",
                    "cluster.Result.v1.state",
                    &format!("{other}.carried"),
                )?;
                Ok(has(&head, "phase", "ready")
                    && has(&result, "phase", "ready")
                    && value(&result, "quote").is_some())
            };
            Ok(ready(a, "node-b")? && ready(b, "node-a")?)
        },
    );
    if let Err(why) = waited {
        // What each node holds, and what its carrier and members program
        // said, to see where it stopped.
        let mut seen = why;
        for (port, node) in [(a, "A"), (b, "B")] {
            let mut node_client = client(port)?;
            for (namespace, r#type) in [
                ("config", "config.Envelope.v1.state"),
                ("config", "config.Header.v1.state"),
                ("config", "config.Content.v1.state"),
                ("cluster", "cluster.Result.v1.state"),
                ("cluster", "cluster.Self.v1.state"),
            ] {
                for record in node_client
                    .list(&store::Collection::new(namespace, r#type))
                    .unwrap_or_default()
                {
                    let spec = String::from_utf8_lossy(&record.spec);
                    let short: Vec<String> = store::Read::of(spec.as_bytes())
                        .fields()
                        .into_iter()
                        .filter(|(name, _)| {
                            !name.starts_with("quote") && name != "header"
                                || r#type.ends_with("Envelope.v1.state")
                        })
                        .filter(|(name, _)| {
                            name != "signer" && name != "content" || !r#type.contains("Header")
                        })
                        .take(14)
                        .map(|(name, value)| format!("{name}={value}"))
                        .collect();
                    seen.push_str(&format!(
                        "\n{node} {type}/{}: {}",
                        record.key.id,
                        short.join(" | ")
                    ));
                }
            }
            for entry in node_client
                .logs(None, 2000)
                .unwrap_or_default()
                .into_iter()
                .filter(|e| {
                    e.program.contains("carrier")
                        || e.text.contains("envelope")
                        || e.text.contains("results")
                        || e.text.contains("carried")
                })
                .take(40)
            {
                seen.push_str(&format!("\n{node} {}: {}", entry.program, entry.text));
            }
        }
        return Err(seen);
    }
    // B took it from A's courier: the document is B's config, held by
    // the envelope.
    let carried = spec(b, "network", "network.Service.v1.configuration", "carried")?;
    if carried.is_empty() {
        return Err("B shows ready, and holds no network.Service.v1.configuration/carried".into());
    }
    Ok(())
}

/// host; powers both off at the end.
fn cluster_checks(
    a: u16,
    b: u16,
    admin: &Admin,
    as_b: &pki::Credentials,
) -> std::result::Result<(), String> {
    for port in [a, b] {
        ready_over_apid(port)?;
    }
    let client = |port: u16| over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string());
    let key = |port: u16| -> std::result::Result<String, String> {
        let nonce = [5u8; 32];
        let mut client = client(port)?;
        let evidence = client
            .attest(&nonce)
            .map(attest::Evidence::from)
            .map_err(|err| format!("attesting over api: {err}"))?;
        let verified = attest::verify(&evidence, &nonce, &client.exporter())?;
        Ok(verified.key.iter().map(|b| format!("{b:02x}")).collect())
    };
    let (key_a, key_b) = (key(a)?, key(b)?);
    let member = |name: &str, port: u16, key: &str| {
        format!(
            "api:\n  namespace: cluster\n  kind: Member\n  version: v1\n  facet: configuration\nspec:\n  name: {name}\n  address: 10.0.2.2:{port}\n  key: {key}\n"
        )
    };
    let apply = |port: u16, text: &str| match client(port)?.apply(text) {
        Ok((true, _)) => Ok(()),
        other => Err(format!("applying on {port} got {other:?}")),
    };
    discovery(a, b, &key_a, &apply)?;
    let shows = |port: u16, name: &str, lines: &[&str]| -> std::result::Result<bool, String> {
        let found = client(port)?
            .get(&store::Key::new("cluster", "cluster.Member.v1.state", name))
            .map_err(|err| format!("reading member {name}: {err}"))?
            .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
            .unwrap_or_default();
        Ok(lines.iter().all(|wanted| holds(&found, wanted)))
    };
    let holds = |port: u16, namespace: &str, name: &str| -> std::result::Result<bool, String> {
        Ok(client(port)?
            .conditions(Some(namespace))
            .map_err(|err| err.to_string())?
            .iter()
            .any(|c| c.name == name && c.status))
    };
    let appraising = |port: u16| holds(port, "cluster", "appraising");
    // No cluster yet: admitting A from B makes one of the two, each
    // document as the other drafted it, with what the cluster needs and
    // what the person grants besides.
    let reads = "  permissions:\n    - r:network.Hostname\n";
    let id = client(b)?
        .list(&store::Collection::new(
            "cluster",
            "cluster.Candidate.v1.state",
        ))
        .map_err(|err| format!("listing candidates: {err}"))?
        .into_iter()
        .find(|record| has(String::from_utf8_lossy(&record.spec), "name", "node-a"))
        .map(|record| record.key.id)
        .ok_or("B no longer lists A as a candidate")?;
    // Admitted as a person would, from where cli reaches the nodes:
    // the host, through each one's forwarded port.
    let (via_a, via_b) = (
        format!("192.168.77.1:50000=127.0.0.1:{a}"),
        format!("192.168.77.2:50000=127.0.0.1:{b}"),
    );
    let (endpoint, signer) = (format!("127.0.0.1:{b}"), admin.signer.display().to_string());
    let (admitted, said) = tool_in(
        &admin.cli,
        &admin.home,
        "cluster",
        &[
            "cluster",
            "admit",
            "--node",
            &endpoint,
            "--signer",
            &signer,
            "--yes",
            "--via",
            &via_a,
            "--via",
            &via_b,
            "--permit",
            "r:network.Hostname",
            &id,
        ],
    )?;
    if !admitted {
        return Err(format!(
            concat!(env!("CLI"), " cluster admit failed: {said}"),
            said = said
        ));
    }
    wait_until(
        "each node to see the other affirming, B with what its document lists",
        Duration::from_secs(180),
        || {
            Ok(shows(
                a,
                "node-b",
                &["tier=affirming", "permission=r:network.Hostname"],
            )? && shows(b, "node-a", &["tier=affirming"])?
                && appraising(a)?
                && appraising(b)?)
        },
    )?;
    // Each showed the release it booted, with its stamp, and the other
    // vouched for it by that: the release names it on the member's state.
    for (port, name) in [(a, "node-b"), (b, "node-a")] {
        let state = client(port)?
            .get(&store::Key::new("cluster", "cluster.Member.v1.state", name))
            .map_err(|err| format!("reading member {name}: {err}"))?
            .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
            .unwrap_or_default();
        if value(&state, "release").is_none() {
            return Err(format!(
                "{name} affirms without the release its stamp names:\n{state}"
            ));
        }
    }
    // B, as the member it is, on A: what its document lists, and nothing
    // else.
    let as_member = || {
        store::client::Client::connect_tls(&format!("127.0.0.1:{a}"), as_b, Some(AFTER_BOOT))
            .map_err(|err| err.to_string())
    };
    let hostname = store::Key::new("network", "network.Hostname.v1.state", "default");
    wait_until(
        "A to let member B read its hostname",
        Duration::from_secs(60),
        || {
            Ok(as_member()?
                .get(&hostname)
                .is_ok_and(|found| found.is_some()))
        },
    )?;
    // What a reader can't read is, to it, not there.
    let read = |key: &store::Key| -> std::result::Result<bool, String> {
        Ok(as_member()?.get(key).is_ok_and(|found| found.is_some()))
    };
    if read(&store::Key::new("storage", "storage.Disk.v1.state", "vda"))? {
        return Err("A let member B read a disk, which its document doesn't list".into());
    }
    if let Ok((true, _)) = as_member()?.apply(&member("c", a, &key_a)) {
        return Err("A took an apply from member B, which its document doesn't let it".into());
    }
    cluster_envelope(a, b)?;
    // A key that is no one's: B's with its last digit changed. Not A's,
    // which A would take for itself (and `distinct` refuses).
    apply(
        a,
        &format!("{}{reads}", member("node-b", b, &stranger_key(&key_b))),
    )?;
    wait_until(
        "A to see B contraindicated and quarantined",
        Duration::from_secs(180),
        // Tampering is proof, so B stays quarantined; A goes on appraising.
        || Ok(shows(a, "node-b", &["tier=contraindicated", "quarantined=true"])? && appraising(a)?),
    )?;
    // Quarantined, B holds nothing on A, whatever its document lists.
    wait_until(
        "A to refuse the quarantined B",
        Duration::from_secs(60),
        || Ok(!read(&hostname)?),
    )?;
    // Unsigned: a client with the admin's credentials that signs nothing.
    let credentials = credentials::admin().map_err(|err| err.to_string())?;
    for port in [a, b] {
        let mut unsigned = store::client::Client::connect_tls(
            &format!("127.0.0.1:{port}"),
            &credentials,
            Some(AFTER_BOOT),
        )
        .map_err(|err| err.to_string())?;
        if let Ok((true, _)) = unsigned.apply(&member("c", a, &key_a)) {
            return Err(format!("an unsigned Member was taken on {port}"));
        }
    }
    client(b)?
        .shutdown()
        .map_err(|err| format!("shutting B down over api: {err}"))?;
    wait_until(
        "A to see the stopped B as none",
        Duration::from_secs(240),
        || shows(a, "node-b", &["tier=none"]),
    )?;
    // T2 (S1): a member down takes nothing from the rest: A goes on
    // appraising, and stays ready.
    if !appraising(a)? || !holds(a, "node", "ready")? {
        return Err("with B stopped, A stopped appraising or being ready".into());
    }
    client(a)?
        .shutdown()
        .map_err(|err| format!("shutting A down over api: {err}"))
}
