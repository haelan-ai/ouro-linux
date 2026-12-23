// SPDX-License-Identifier: MPL-2.0

//! A release this node is asked to boot and hasn't staged, fetched from the
//! cluster's members that keep it (`held`), and staged as an upgrade from
//! a client is: each part is written where the API stages an upgrade's,
//! published together, so the plugin checks and stages it exactly as it would
//! one sent to it. Each part is checked against the SHA-256 the member
//! listed it by, chunk by chunk by the holdings program and whole here;
//! each extension's tree against the root its image pins; and the release
//! by trust as staging checks any.

use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use store::{
    Collection, HOLDINGS_SOCKET, Key, SOCKET, TRUST_SOCKET,
    client::{Client, Selection},
    upload::Incoming,
};

use crate::{
    CERTIFICATE, MANIFEST, NAMESPACE, ROOT, SIGNATURE, STAGED, STAGED_STATE, STAMP,
    STAMP_SIGNATURE,
    held::{self, FILE_STATE},
    staging,
};

/// How long the holdings program has to answer a call.
const ASK: Duration = Duration::from_secs(120);
/// How long a part another node is fetching is waited for.
const COMING: Duration = Duration::from_secs(30 * 60);
/// How long a member has to list a release, once asked for.
const LISTING: Duration = Duration::from_secs(10 * 60);
/// How long staging has, once every part is in place.
const STAGING: Duration = Duration::from_secs(10 * 60);

/// A part of a release, as a member lists it: its SHA-256 and length.
struct Listed {
    name: String,
    sha256: [u8; 32],
    length: u64,
}

/// Fetches `release` from the members that keep it and stages it, saying
/// each step to `say`.
pub fn stage(release: &str, say: &mut dyn FnMut(&str)) -> Result<Selection, String> {
    // A member that staged it a moment ago hashes it before it lists it,
    // and a rollout may be sent right after the release was staged.
    say("finding a member that keeps it");
    let started = Instant::now();
    let parts = loop {
        match listed(release) {
            Ok(parts) => break parts,
            Err(why) if started.elapsed() >= LISTING => return Err(why),
            Err(_) => thread::sleep(Duration::from_secs(10)),
        }
    };
    let part = |name: &str| {
        parts
            .iter()
            .find(|part| part.name == name)
            .ok_or_else(|| format!("no member lists the {name} of {release}"))
    };
    let incoming = Incoming::begin(Path::new(ROOT))?;
    let dir = incoming.dir();
    let path = |published: &str| dir.join(Path::new(published).file_name().expect("staging file"));
    let mut holdings = Client::connect(HOLDINGS_SOCKET)
        .map_err(|err| format!("the cluster's holdings aren't served: {err}"))?;
    holdings.set_timeout(Some(ASK));

    say("fetching shown");
    let shown_file = dir.join("fetching.shown");
    fetch(&mut holdings, part("shown")?, &shown_file)?;
    let shown = fs::read_to_string(&shown_file)
        .ok()
        .ok_or_else(|| "the stamp and manifest it came with weren't fetched".to_owned())
        .and_then(|text| {
            release::Shown::decode(&text)
                .map_err(|why| format!("the stamp and manifest it came with: {why}"))
        })?;
    let _ = fs::remove_file(&shown_file);
    // Only a hint about which files to fetch. Boot will authenticate
    // the stamp against the bytes and the node's own anchors.
    let named = release::Stamp::decode(&String::from_utf8_lossy(&shown.stamp))
        .map(|stamp| format!("sha256:{}", release::hex(&stamp.image.hash)));
    if named.as_deref() != Some(release) {
        return Err(format!("the stamp doesn't name {release}"));
    }

    say("fetching image");
    let image_file = dir.join("fetching.efi");
    fetch(&mut holdings, part("image")?, &image_file)?;
    let image = fs::read(&image_file).map_err(|err| format!("reading the image: {err}"))?;
    // The member controls the incoming bytes. Authenticate them before
    // interpreting a pin as a file name or an offset.
    if staging::verify(&image, &shown)?.image() != release {
        return Err("the fetched image is not the requested release".to_owned());
    }
    let pins = release::pins(&image).map_err(|err| format!("the image's pins: {err}"))?;
    drop(image);
    for pin in &pins {
        if Path::new(&pin.name).file_name() != Some(pin.name.as_ref()) {
            return Err("an extension name must be one file name".to_owned());
        }
        say(&format!("fetching extension {}", pin.name));
        let fetching = dir.join(format!("{}.fetching", pin.name));
        fetch(
            &mut holdings,
            part(&format!("extension {}", pin.name))?,
            &fetching,
        )?;
        let mut block = vec![0; held::VERITY_BLOCK as usize];
        File::open(&fetching)
            .and_then(|mut file| {
                file.seek(SeekFrom::Start(held::top(pin)))?;
                file.read_exact(&mut block)
            })
            .map_err(|err| format!("reading extension {}: {err}", pin.name))?;
        if !held::top_hashes(&block, pin).map_err(|err| err.to_string())? {
            let _ = fs::remove_file(&fetching);
            return Err(format!(
                "extension {}'s tree isn't the one its image pins",
                pin.name
            ));
        }
        fs::rename(&fetching, dir.join(format!("{}.extension", pin.name)))
            .map_err(|err| err.to_string())?;
    }

    // What an upgrade's first chunk carries, then the image, last, whole.
    let write =
        |name: &str, bytes: &[u8]| fs::write(path(name), bytes).map_err(|err| err.to_string());
    write(STAMP, &shown.stamp)?;
    write(STAMP_SIGNATURE, &shown.stamp_signature)?;
    write(MANIFEST, &shown.manifest)?;
    write(SIGNATURE, &shown.signature)?;
    if let Some(certificate) = &shown.certificate {
        write(CERTIFICATE, certificate.as_bytes())?;
    }
    say("staging");
    fs::rename(&image_file, path(STAGED)).map_err(|err| err.to_string())?;
    let receipt = incoming.publish()?;
    let started = Instant::now();
    while started.elapsed() < STAGING {
        if let Some(staged) = staging::slots()?.find(release, Some(receipt.transfer())) {
            return Ok(staged);
        }
        if let Some(why) = refused(receipt.transfer()) {
            return Err(format!("staging refused it: {why}"));
        }
        thread::sleep(Duration::from_secs(1));
    }
    Err("staging didn't finish in time".to_owned())
}

/// The parts of `release` the first member that keeps it whole lists.
fn listed(release: &str) -> Result<Vec<Listed>, String> {
    let sockets: Vec<PathBuf> = fs::read_dir(store::MEMBERS_DIR)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "sock"))
                .collect()
        })
        .unwrap_or_default();
    let mut why = Vec::new();
    for socket in sockets {
        let member = socket
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let records = Client::connect(&socket)
            .map_err(|err| err.to_string())
            .and_then(|mut client| {
                client
                    .list(&Collection::new(NAMESPACE, FILE_STATE))
                    .map_err(|err| err.to_string())
            });
        let records = match records {
            Ok(records) => records,
            Err(err) => {
                why.push(format!("{member}: {err}"));
                continue;
            }
        };
        if let Some(parts) = one_slot(&records, release) {
            return Ok(parts);
        }
        why.push(format!("{member} keeps none of it"));
    }
    if why.is_empty() {
        return Err(format!(
            "{release} isn't staged here, and this node reaches no member to fetch it from"
        ));
    }
    Err(format!(
        "{release} isn't staged here, and no member keeps it whole: {}",
        why.join("; ")
    ))
}

/// A member can hold two compositions of one base. Every part must
/// come from the same slot. The release and slot lists are parallel.
fn one_slot(records: &[store::Record], release: &str) -> Option<Vec<Listed>> {
    crate::SLOTS.into_iter().find_map(|slot| {
        let parts: Vec<Listed> = records
            .iter()
            .filter_map(|record| {
                let read = store::Read::of(&record.spec);
                read.all("release")
                    .zip(read.all("slot"))
                    .any(|pair| pair == (release, slot))
                    .then_some(())?;
                Some(Listed {
                    name: read.get("part")?.to_owned(),
                    sha256: digest(&record.key.id)?,
                    length: read.get("length")?.parse().ok()?,
                })
            })
            .collect();
        (parts.iter().any(|p| p.name == "image") && parts.iter().any(|p| p.name == "shown"))
            .then_some(parts)
    })
}

/// Fetches the part into `path`, through the holdings program, and checks
/// the whole against its SHA-256.
fn fetch(holdings: &mut Client, part: &Listed, path: &Path) -> Result<(), String> {
    let files = Collection::new(NAMESPACE, FILE_STATE);
    let started = Instant::now();
    let list = loop {
        let list = holdings
            .chunks(&files, &part.sha256, 0)
            .map_err(|err| format!("the {}: {err}", part.name))?;
        if list.coming.is_empty() {
            break list;
        }
        if started.elapsed() > COMING {
            return Err(format!(
                "the {} is still coming: {}",
                part.name, list.coming
            ));
        }
        thread::sleep(Duration::from_secs(5));
    };
    if list.length != part.length {
        return Err(format!(
            "the {} is listed as {} bytes, and its chunks say {}",
            part.name, part.length, list.length
        ));
    }
    let mut file = File::create(path).map_err(|err| format!("{}: {err}", path.display()))?;
    holdings
        .read_held(&files, &part.sha256, 0, part.length, &mut |piece| {
            file.write_all(piece)
        })
        .map_err(|err| format!("fetching the {}: {err}", part.name))?;
    file.sync_all().map_err(|err| err.to_string())?;
    drop(file);
    let mut trust = Client::connect_waiting(TRUST_SOCKET, Duration::from_secs(5))
        .map_err(|err| format!("reaching trust: {err}"))?;
    let digest = File::open(path)
        .map_err(|err| err.to_string())
        .and_then(|mut file| trust.sha256(&mut file).map_err(|err| err.to_string()))?;
    if digest != part.sha256 {
        let _ = fs::remove_file(path);
        return Err(format!("the {} isn't what it was listed as", part.name));
    }
    Ok(())
}

/// A different upload's refusal says nothing about this one.
fn refused(transfer: &str) -> Option<String> {
    let record = Client::connect(Path::new(SOCKET))
        .ok()?
        .get(&Key::new(NAMESPACE, STAGED_STATE, "default"))
        .ok()??;
    let spec = String::from_utf8_lossy(&record.spec).into_owned();
    let read = store::Read::of(spec.as_bytes());
    let field = |name: &str| read.get(name).map(str::to_owned);
    (field("transfer")?.as_str() == transfer).then_some(())?;
    field("error")
}

/// A record's ID, a SHA-256 in hex, as bytes.
fn digest(id: &str) -> Option<[u8; 32]> {
    if id.len() != 64 {
        return None;
    }
    let mut out = [0; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(id.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(slot: &str, name: &str, digest: u8) -> store::Record {
        store::Record {
            key: Key::new(NAMESPACE, FILE_STATE, &format!("{digest:02x}").repeat(32)),
            version: 1,
            spec: format!("release: base\nslot: {slot}\npart: {name}\nlength: 1\n").into_bytes(),
            phase: store::Phase::Active,
            finalizers: Vec::new(),
        }
    }

    #[test]
    fn parts_from_two_stamps_of_the_same_release_cannot_mix() {
        let mut records = vec![part("A", "image", 1), part("B", "shown", 2)];
        assert!(one_slot(&records, "base").is_none());
        records.push(part("A", "shown", 3));
        records.push(part("B", "image", 4));
        let chosen = one_slot(&records, "base").unwrap();
        assert_eq!(chosen.len(), 2);
        assert_eq!(chosen[0].sha256, [1; 32]);
        assert_eq!(chosen[1].sha256, [3; 32]);
    }
}
