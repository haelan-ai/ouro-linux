// SPDX-License-Identifier: MPL-2.0

//! What trust needs from the machine before a node is installed on it
//! (`config::prerequisite`): a TPM (`tpm`, needed), and IMA measuring into
//! it (`ima`, a warning: IMA always appraises, as init sets it, and on a
//! board whose TPM comes up after IMA starts, it measures without one).

use std::{path::Path, thread, time::Duration};

use config::prerequisite;
use config::schema::{Described, Nature, Observed, Shape};
use store::{Collection, Key, SOCKET, client::Client};

const NAMESPACE: &str = "trust";

/// Whether the firmware describes a TPM, and how: for why there's none.
fn described() -> Option<&'static str> {
    if Path::new("/sys/firmware/acpi/tables/TPM2").exists() {
        return Some("the firmware's ACPI tables describe one");
    }
    let listed = std::fs::read_dir("/sys/bus/tee/devices")
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false);
    listed.then_some("OP-TEE lists a trusted application")
}

/// The `tpm` prerequisite: holds once trust opened the TPM and it
/// answered; else why, telling a TPM the firmware doesn't describe (off in
/// its setup) from one it describes that no driver took.
fn tpm(opened: &Result<(), String>) -> store::Written {
    // A board whose firmware TPM keeps its files through Linux (`tee=ree`):
    // the TPM is there only once the TEE's supplicant serves them, and on
    // a boot from no disk they're kept in memory, so nothing sealed lasts.
    let ree = std::fs::read("/etc/board")
        .is_ok_and(|board| store::Read::of(&board).get("tee") == Some("ree"));
    let diskless = disk_none();
    let why = match (opened, described()) {
        (Ok(()), _) if ree && diskless => Some(
            "the TPM keeps its state in memory on a boot from no disk: nothing sealed lasts past a restart"
                .to_owned(),
        ),
        (Ok(()), _) => None,
        (Err(err), _) if ree => Some(format!(
            "no TPM yet: the firmware's TPM appears once the TEE's supplicant serves its files ({err})"
        )),
        (Err(err), Some(how)) => Some(format!("{how}, but no driver took it: {err}")),
        (Err(_), None) => {
            Some("the firmware describes no TPM: it may be off in the firmware's setup".to_owned())
        }
    };
    prerequisite::spec(
        opened.is_ok(),
        true,
        "a TPM 2.0, which seals the disk keys and measures what boots",
        why.as_deref(),
        "kernel",
    )
}

/// Whether init found no boot disk (`/run/node/run/boot-disk` says
/// `none`), as on a network boot.
fn disk_none() -> bool {
    std::fs::read_to_string("/run/node/run/boot-disk").is_ok_and(|text| text.trim() == "none")
}

/// The `ima` prerequisite: IMA appraises always; whether it measures into
/// the TPM, which PCR 10 says, zeros while IMA's list grows meaning it
/// started before the TPM was there.
fn ima(pcr10: Option<[u8; 32]>) -> store::Written {
    let bypassed = pcr10.is_some_and(|value| value == [0; 32]);
    let why = match pcr10 {
        None => Some("there's no TPM to measure into"),
        Some(_) if bypassed => Some(
            "programs are appraised but not measured into the TPM: IMA started before the TPM was there, so attestation can't vouch for them",
        ),
        Some(_) => None,
    };
    prerequisite::spec(
        true,
        false,
        "IMA appraising every program, and measuring it into the TPM",
        why,
        "kernel",
    )
}

/// Publishes trust's prerequisites and keeps them, as long as trust runs:
/// with `opened` how opening the TPM went, and `pcr10` the TPM's PCR 10.
pub fn publish(opened: Result<(), String>, pcr10: Option<[u8; 32]>) {
    let records = [("tpm", tpm(&opened)), ("ima", ima(pcr10))];
    let anchors = anchors();
    thread::spawn(move || {
        loop {
            match keep(&records, &anchors) {
                Ok(store) => {
                    // Held while trust runs: the records go with the writer.
                    loop {
                        thread::park();
                        let _ = &store;
                    }
                }
                Err(err) => {
                    println!(
                        "trust: publishing its prerequisites failed: {err}; again in a second"
                    );
                    thread::sleep(Duration::from_secs(1));
                }
            }
        }
    });
}

/// What the image this node booted pins, `trust.Anchors.v1.state/default`:
/// each anchor's SHA-256, of its certificate's DER, as the ceremony's
/// `public/fingerprints` writes it, so a rotation can see a node took it.
const ANCHORS: &str = "trust.Anchors.v1.state";

/// What the booted image pins, and each field it may hold.
const PINNED: Described = Described::new(
    "trust.Anchors.v1.state",
    "the trust anchors the booted image pins: the certificates this node trusts, each by its SHA-256",
    &[
        Observed {
            name: "release-root",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the SHA-256 of the project's release root the booted image pins, in DER",
        },
        Observed {
            name: "release",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the SHA-256 of the release key's certificate the booted image pins, in DER",
        },
        Observed {
            name: "access",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the SHA-256 of the organization's access CA the booted image pins, in DER",
        },
        Observed {
            name: "config",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the SHA-256 of the organization's config CA the booted image pins, in DER",
        },
        Observed {
            name: "node",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the SHA-256 of the organization's node CA the booted image pins, in DER",
        },
        Observed {
            name: "db",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the SHA-256 of the organization's db certificate, which signs its images the booted image pins, in DER",
        },
    ],
);

fn anchors() -> store::Written {
    let mut lines = Vec::new();
    if let Some(anchors) = std::fs::read(pki::ANCHORS)
        .ok()
        .and_then(|bytes| pki::Anchors::decode(&bytes))
    {
        let fingerprint = |pem: &str| {
            release::der(pem).map(|der| format!("sha256:{}", release::hex(&attest::sha256(&der))))
        };
        let pins = [
            (
                config::field!(PINNED, "release-root"),
                anchors.release_root.as_deref(),
            ),
            (
                config::field!(PINNED, "release"),
                Some(anchors.release.as_str()),
            ),
            (
                config::field!(PINNED, "access"),
                Some(anchors.access.as_str()),
            ),
            (config::field!(PINNED, "config"), anchors.config.as_deref()),
            (config::field!(PINNED, "node"), anchors.node.as_deref()),
            (config::field!(PINNED, "db"), anchors.db.as_deref()),
        ];
        for (name, pem) in pins {
            if let Some(fingerprint) = pem.and_then(fingerprint) {
                lines.push((name, fingerprint));
            }
        }
    }
    // Its last line ends, as the anchors were first published.
    PINNED.write(&lines, "kernel").ended()
}

fn keep(
    records: &[(&str, store::Written)],
    anchors: &store::Written,
) -> Result<Client, Box<dyn std::error::Error>> {
    let mut store = Client::connect_waiting(SOCKET, Duration::from_secs(30))?;
    let r#type = prerequisite::r#type(NAMESPACE);
    store.claim_described(
        &[Collection::new(NAMESPACE, &r#type)],
        &prerequisite::DESCRIBED.published(&[], prerequisite::MARKS),
    )?;
    store.claim_described(
        &[Collection::new(NAMESPACE, ANCHORS)],
        &PINNED.published(&[], &[]),
    )?;
    let key = Key::new(NAMESPACE, ANCHORS, "default");
    match store.get(&key)? {
        None => drop(store.create(key, anchors.clone())?),
        Some(old) => drop(store.update(&key, old.version, anchors.clone())?),
    }
    for (name, spec) in records {
        let key = Key::new(NAMESPACE, &r#type, name);
        match store.get(&key)? {
            None => drop(store.create(key, spec.clone())?),
            Some(old) => drop(store.update(&key, old.version, spec.clone())?),
        }
    }
    Ok(store)
}
