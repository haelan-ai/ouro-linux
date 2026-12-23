// SPDX-License-Identifier: MPL-2.0

//! Check the evidence left by changes, replay and
//! refusal.

use super::expectations::{INSECURE_STEPS, ON_A_STEPS};
use super::hardware::link_counts;
use crate::interactive::tell_monitor;
use crate::kernel::variables;
use crate::scenarios::{AFTER_BOOT, boot_machine, missing, over_apid, recovered};
use crate::{Result, root, secureboot};
use lab::{has, holds, value, wait_until};
use std::path::Path;
use std::time::{Duration, Instant};
use std::{fs, thread};

/// Offer, the example `examples/intents/offer`: its intent, applied as it stands,
/// asks what QEMU's DHCP server would offer eth0, taking no lease, and the
/// answer is QEMU's network: the address, router and name server.
pub(super) fn offer(disk: &Path) -> Result {
    let example = fs::read_to_string(root().join("examples/intents/offer/offer.yaml"))?;
    let console = boot_machine(disk, |line, port| {
        if line.starts_with("reboot: the hostname is") {
            let mut client = over_apid(port, Some(AFTER_BOOT))?;
            match client.apply(&example) {
                Ok((true, _)) => {}
                other => return Err(format!("applying the offer example got {other:?}").into()),
            }
            let deadline = Instant::now() + Duration::from_secs(30);
            let answer = loop {
                let answers = client
                    .list(&store::Collection::new(
                        "network",
                        "network.Offer.v1.result",
                    ))
                    .map_err(|err| format!("reading the offer over api: {err}"))?;
                if let Some(done) = answers
                    .iter()
                    .map(|answer| String::from_utf8_lossy(&answer.spec).into_owned())
                    .find(|spec| has(spec, "phase", "done"))
                {
                    break done;
                }
                if Instant::now() > deadline {
                    return Err(format!("the offer never came back done: {answers:?}").into());
                }
                thread::sleep(Duration::from_millis(250));
            };
            for wanted in [
                "address=10.0.2.15/24",
                "router=10.0.2.2",
                "nameserver=10.0.2.3",
            ] {
                if !holds(&answer, wanted) {
                    return Err(format!("the offer said {answer:?}, without {wanted}").into());
                }
            }
            link_counts(&mut client)?;
            tell_monitor(disk, &["quit"])?;
        }
        Ok(())
    })?;
    missing("offer", &ON_A_STEPS, &console)?;
    println!(
        "xtask: the offer example asked QEMU's DHCP server, and heard 10.0.2.15/24, router 10.0.2.2, name server 10.0.2.3"
    );
    Ok(())
}

/// Insecure: with Secure Boot off, PCR 7 isn't what the partitions' keys
/// were sealed to: the firmware still starts the image, but the node can't
/// open its partitions. init locks their keys all the same and starts the
/// rest; once the boot plugin says Secure Boot is off, the host stops the
/// machine.
pub(super) fn insecure(disk: &Path) -> Result {
    let vars = variables(disk)?;
    fs::remove_file(&vars)?;
    secureboot::blank(&vars)?;
    let console = boot_machine(disk, |line, _| {
        if line.starts_with("boot: Secure Boot is") {
            tell_monitor(disk, &["quit"])?;
        }
        Ok(())
    })?;
    missing("insecure", &INSECURE_STEPS, &console)?;
    println!("xtask: with Secure Boot off, couldn't open its encrypted partitions");
    Ok(())
}

/// Checks over `client`, on the boot after the first, that the first
/// boot's changes came back with the disk, its history whole and proven,
/// and its recovery showing; and fetches the new recovery phrase, once.
/// Waits, up to 30 s, for the history's anchor on the node at `client`:
/// the history shows its changes, puts back what it keeps, then puts its
/// anchor, and the node answers before it has, so a step that reads any of
/// it right after a boot waits for this first. Says how long it took.
pub(super) fn history_back(client: &mut store::client::Client) -> std::result::Result<(), String> {
    let key = store::Key::new("history", "history.Anchor.v1.state", "default");
    let asked = Instant::now();
    wait_until("the history's anchor", Duration::from_secs(30), || {
        Ok(client.get(&key).map_err(|err| err.to_string())?.is_some())
    })?;
    println!(
        "xtask: the history's anchor was back after {:?}",
        asked.elapsed()
    );
    Ok(())
}

/// The newest change the node at `client` shows, by its number: the store
/// shows only the newest 64, so a count of them stops growing, a number
/// doesn't.
pub(super) fn newest_change(
    client: &mut store::client::Client,
) -> std::result::Result<u64, String> {
    Ok(client
        .list(&store::Collection::new(
            "history",
            "history.Change.v1.state",
        ))
        .map_err(|err| format!("reading the history: {err}"))?
        .iter()
        .filter_map(|change| change.key.id.parse::<u64>().ok())
        .max()
        .unwrap_or_default())
}

/// The mirror fixture's token, the plain text every reader must be shown
/// masked, read from the fixture's own source so there's one definition:
/// a check holding another copy would pass on anything once they differed.
pub(crate) fn mirror_token() -> &'static str {
    const SOURCE: &str = include_str!("../../../../tests/fixtures/mirror/src/main.rs");
    SOURCE
        .lines()
        .find_map(|line| line.strip_prefix("pub const TOKEN: &str = \""))
        .and_then(|rest| rest.strip_suffix("\";"))
        .expect("the mirror fixture defines pub const TOKEN")
}

pub(super) fn replayed(client: &mut store::client::Client) -> Result {
    history_back(client)?;
    // This boot came from slot A's entry, and the firmware says Secure
    // Boot is on, as boot reads it through trust.
    let slot = client
        .get(&store::Key::new("boot", "boot.Slot.v1.state", "A"))
        .map_err(|err| format!("reading slot A over api: {err}"))?
        .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
        .unwrap_or_default();
    if !has(&slot, "secure-boot", "true") {
        return Err(format!("slot A doesn't say Secure Boot is on: {slot:?}").into());
    }
    // The first boot's changes came back with the disk: the history
    // reads over the API, each change chained to the one before,
    // the client's own among them.
    let changes = client
        .list(&store::Collection::new(
            "history",
            "history.Change.v1.state",
        ))
        .map_err(|err| format!("reading the history over api: {err}"))?;
    let spec = |c: &store::Record| String::from_utf8_lossy(&c.spec).into_owned();
    let chained = changes
        .iter()
        .all(|c| c.key.id == "1" || value(spec(c), "parent").is_some());
    let changed = changes.iter().any(|c| {
        store::Read::of(spec(c).as_bytes())
            .all("changed")
            .any(|d| d.starts_with("network.Link.v1.configuration/eth0"))
    });
    // Every apply config kept is signed, so it names no namespace
    // as unsigned for a sign-off.
    let saved = client
        .get(&store::Key::new(
            "config",
            "config.Saved.v1.state",
            "default",
        ))
        .map_err(|err| format!("reading config's saved state over api: {err}"))?
        .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
        .unwrap_or_default();
    if !has(&saved, "loaded", "true") || store::Read::of(saved.as_bytes()).get("unsigned").is_some()
    {
        return Err(format!("config's saved state read back as {saved:?}").into());
    }
    // Each config change names who signed it: the test signer.
    let signed = changes.iter().any(|c| has(spec(c), "signer", "test"));
    if changes.len() < 2 || !chained || !changed || !signed {
        return Err(format!("the history read back as {changes:?}").into());
    }
    // Its raw objects hash to their names, and the newest change's
    // parent is there too: anyone can check it with SHA-256 alone.
    let newest_hash = changes
        .iter()
        .max_by_key(|c| c.key.id.parse::<u64>().unwrap_or(0))
        .and_then(|c| value(spec(c), "hash"))
        .ok_or("the history has no newest change")?;
    let mut raw = |name: &str| -> std::result::Result<Vec<u8>, String> {
        let object = client
            .get(&store::Key::new("history", "history.Object.v1.state", name))
            .map_err(|err| format!("reading object {name} over api: {err}"))?
            .ok_or_else(|| format!("object {name} isn't published"))?;
        let hashed: String = attest::sha256(&object.spec)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if hashed != name {
            return Err(format!("object {name} hashes to {hashed}"));
        }
        Ok(object.spec)
    };
    let object = String::from_utf8_lossy(&raw(&newest_hash)?).into_owned();
    if let Some(parent) = object.lines().find_map(|l| l.strip_prefix("parent ")) {
        raw(parent)?;
    }

    // The first boot shut down cleanly: nothing lost, nothing set aside.
    let anchor = client
        .get(&store::Key::new(
            "history",
            "history.Anchor.v1.state",
            "default",
        ))
        .map_err(|err| format!("reading the history's anchor: {err}"))?
        .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
        .unwrap_or_default();
    for wanted in ["shutdown=orderly", "lost=0", "set-aside=0"] {
        if !holds(&anchor, wanted) {
            return Err(format!("after a clean shutdown the anchor says {anchor:?}").into());
        }
    }
    history_proven(client)?;
    // The first boot's recovery shows in this boot's attestation;
    // the admin fetches the new phrase, once, which sees it.
    if !recovered(client)? {
        return Err("the attestation doesn't show the first boot's recovery".into());
    }
    // The phrase is a secret: never read, and fetched once.
    let phrase = store::Key::new("trust", "trust.Recovery.v1.secret", "default");
    match client.get(&phrase) {
        Err(store::client::Error::Store(store::Error::Secret(_))) => {}
        other => return Err(format!("reading the recovery phrase gave {other:?}").into()),
    }
    let waiting = client
        .list(&phrase.collection())
        .map_err(|err| format!("listing the secrets waiting over api: {err}"))?;
    if !(waiting.len() == 1 && waiting[0].key == phrase && waiting[0].spec.is_empty()) {
        return Err(format!("the waiting secrets were listed as {waiting:?}").into());
    }
    let fetched = client
        .fetch(&phrase)
        .map_err(|err| format!("fetching the recovery phrase over api: {err}"))?
        .map(|secret| String::from_utf8_lossy(&secret.spec).into_owned());
    // Its phrase: 32 letters and digits, in eight groups of four.
    let said = fetched.as_deref().and_then(|spec| {
        store::Read::of(spec.as_bytes())
            .get("phrase")
            .map(str::to_owned)
    });
    if said.as_ref().is_none_or(|phrase| phrase.len() != 39) {
        return Err(format!("the new recovery phrase over apid was {fetched:?}").into());
    }
    if client
        .fetch(&phrase)
        .map_err(|err| format!("fetching the recovery phrase over api: {err}"))?
        .is_some()
    {
        return Err("the recovery phrase could be fetched twice".into());
    }
    // The phrase rotated, by intent: the node makes a new one, which
    // waits to be fetched, and is not the one fetched before.
    let rotation = "api:\n  namespace: trust\n  kind: Rotation\n  version: v1\n  facet: action\nspec:\n  secret: recovery\n";
    match client.apply(rotation) {
        Ok((true, _)) => {}
        other => return Err(format!("rotating the recovery phrase got {other:?}").into()),
    }
    let answers = store::Collection::new("trust", "trust.Rotation.v1.result");
    wait_until("the rotation's answer", Duration::from_secs(30), || {
        Ok(client
            .list(&answers)
            .map_err(|err| err.to_string())?
            .iter()
            .any(|r| has(String::from_utf8_lossy(&r.spec), "phase", "done")))
    })?;
    let state = client
        .get(&store::Key::new(
            "trust",
            "trust.Recovery.v1.state",
            "default",
        ))
        .map_err(|err| err.to_string())?
        .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
        .unwrap_or_default();
    if !has(&state, "fetched", "false") {
        return Err(
            format!("after a rotation, the phrase doesn't wait to be fetched: {state:?}").into(),
        );
    }
    let rotated = client
        .fetch(&phrase)
        .map_err(|err| format!("fetching the rotated phrase: {err}"))?
        .map(|secret| String::from_utf8_lossy(&secret.spec).into_owned());
    if rotated.is_none() || rotated == fetched {
        return Err(format!("the rotated phrase was {rotated:?}, the old one {fetched:?}").into());
    }
    Ok(())
}

/// Attestation proves the history: the TPM certifies its NV index, which
/// never resets, and every change the node publishes, but those set aside
/// as lost to an unclean shutdown, replayed from the oldest one's anchor,
/// gives it.
pub(super) fn history_proven(
    client: &mut store::client::Client,
) -> std::result::Result<(), String> {
    let changes = client
        .list(&store::Collection::new(
            "history",
            "history.Change.v1.state",
        ))
        .map_err(|err| format!("reading the history over api: {err}"))?;
    let spec = |c: &store::Record| String::from_utf8_lossy(&c.spec).into_owned();
    let mut ordered: Vec<&store::Record> = changes
        .iter()
        .filter(|c| !has(spec(c), "set-aside", "yes"))
        .collect();
    ordered.sort_by_key(|c| c.key.id.parse::<u64>().unwrap_or(0));
    let field = |c: &store::Record, key: &str| value(spec(c), key);
    let bytes = |hex: &str| -> [u8; 32] {
        let mut out = [0u8; 32];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(hex.get(i * 2..i * 2 + 2).unwrap_or("00"), 16).unwrap_or(0);
        }
        out
    };
    let anchor = ordered
        .first()
        .and_then(|c| field(c, "anchor"))
        .map_or([0; 32], |hex| bytes(&hex));
    let hashes: Vec<[u8; 32]> = ordered
        .iter()
        .filter_map(|c| field(c, "hash"))
        .map(|hex| bytes(&hex))
        .collect();
    let nonce = [9u8; 32];
    let evidence = client
        .attest(&nonce)
        .map(attest::Evidence::from)
        .map_err(|err| format!("attesting over api: {err}"))?;
    let certified = attest::verify(&evidence, &nonce, &client.exporter())?.history;
    if certified != Some(attest::replay(anchor, &hashes)) {
        return Err(format!(
            "the TPM certifies the history at {certified:?}, but its {} changes replay elsewhere",
            hashes.len()
        ));
    }
    Ok(())
}
