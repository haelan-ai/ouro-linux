// SPDX-License-Identifier: MPL-2.0

//! The courier: passes each envelope this node holds on to a few members
//! (`cluster::envelopes::neighbors`), through their sockets, so a rollout
//! reaches every member without each sending to every other. To a member
//! that's behind it sends each header it misses, alone, oldest first,
//! then the newest with its content, or alone to one the header doesn't
//! list (I8). Every member checks what it gets as it would from the API:
//! the signature, the signer's permissions, revocation and the chain.

use std::{collections::BTreeMap, thread, time::Duration};

use cluster::envelopes::{listed, missing, neighbors};
use envelope::{Digest, Header};
use store::{Collection, Key, SOCKET, client::Client, member_socket};

/// How often it looks for members behind.
const EVERY: Duration = Duration::from_secs(5);

/// How long a member has to take a delivery.
const TIMEOUT: Duration = Duration::from_secs(30);

/// A kept header, as `config.Header.v1.state` holds it: what it says, its
/// text as signed, the signature and its signer's certificate.
struct Signed {
    header: Header,
    text: String,
    signature: Vec<u8>,
    signer: String,
}

/// Runs for as long as the program does.
pub fn run() {
    thread::spawn(|| {
        // What it last said of each member and envelope, so a refusal is
        // said once, not every round.
        let mut said: BTreeMap<String, String> = BTreeMap::new();
        loop {
            if let Err(why) = round(&mut said) {
                let line = format!("carrier: carrying envelopes: {why}");
                if said.get("") != Some(&line) {
                    println!("{line}");
                    said.insert(String::new(), line);
                }
            }
            thread::sleep(EVERY);
        }
    });
}

fn round(said: &mut BTreeMap<String, String>) -> Result<(), String> {
    let mut store = Client::connect(SOCKET).map_err(|err| err.to_string())?;
    let Some(me) = field(
        store
            .get(&Key::new("cluster", "cluster.Self.v1.state", "default"))
            .map_err(|err| err.to_string())?,
        "name",
    ) else {
        // Not a member yet: nothing to carry.
        return Ok(());
    };
    let reached: Vec<String> = crate::members()?.into_iter().map(|m| m.name).collect();
    if reached.is_empty() {
        return Ok(());
    }
    let mut all = reached.clone();
    all.push(me.clone());
    let headers: BTreeMap<Digest, Signed> = store
        .list(&Collection::new("config", "config.Header.v1.state"))
        .map_err(|err| err.to_string())?
        .into_iter()
        .filter_map(|record| signed(&String::from_utf8_lossy(&record.spec)))
        .map(|signed| (signed.header.digest(), signed))
        .collect();
    let contents: BTreeMap<String, String> = store
        .list(&Collection::new("config", "config.Content.v1.state"))
        .map_err(|err| err.to_string())?
        .into_iter()
        .filter_map(|record| {
            // Its text, exactly as held: the record's name is its digest.
            let text = store::Read::of(&record.spec).get("content")?.to_owned();
            let digest = Digest::parse(&record.key.id)?;
            (Digest::of(text.as_bytes()) == digest).then_some((record.key.id, text))
        })
        .collect();
    let known: BTreeMap<Digest, Header> = headers
        .iter()
        .map(|(digest, signed)| (*digest, signed.header.clone()))
        .collect();
    for head in store
        .list(&Collection::new("config", "config.Envelope.v1.state"))
        .map_err(|err| err.to_string())?
    {
        let name = head.key.id.clone();
        let spec = String::from_utf8_lossy(&head.spec).into_owned();
        // The newest it knows: a serial waiting its turn, else the head.
        let newest = lines(&spec, "target-header")
            .into_iter()
            .next()
            .or_else(|| lines(&spec, "header").into_iter().next())
            .and_then(|digest| Digest::parse(&digest));
        let Some(newest) = newest else {
            continue;
        };
        let Some(ours) = headers.get(&newest) else {
            continue;
        };
        for member in neighbors(&me, &all, ours.header.content) {
            if !reached.contains(&member) {
                continue;
            }
            let outcome = deliver(&member, &name, newest, &headers, &known, &contents);
            let key = format!("{member}/{name}");
            if said.get(&key) != Some(&outcome) {
                if !outcome.is_empty() {
                    println!("carrier: envelope {name} to {member}: {outcome}");
                }
                said.insert(key, outcome);
            }
        }
    }
    Ok(())
}

/// Brings `member` up to `newest` of envelope `name`, if it's behind:
/// what came of it, or nothing when there was nothing to do.
fn deliver(
    member: &str,
    name: &str,
    newest: Digest,
    headers: &BTreeMap<Digest, Signed>,
    known: &BTreeMap<Digest, Header>,
    contents: &BTreeMap<String, String>,
) -> String {
    let mut peer = match Client::connect(member_socket(member)) {
        Ok(peer) => peer,
        Err(err) => return format!("not reached: {err}"),
    };
    peer.set_timeout(Some(TIMEOUT));
    let head = match peer.get(&Key::new("config", "config.Envelope.v1.state", name)) {
        Ok(head) => head,
        Err(err) => return format!("its head can't be read: {err}"),
    };
    let spec = head.map(|h| String::from_utf8_lossy(&h.spec).into_owned());
    // Where it stands: a serial waiting its turn there, else its head.
    let at = |name: &str| {
        spec.as_deref().and_then(|s| {
            lines(s, &format!("target-{name}"))
                .into_iter()
                .next()
                .or_else(|| lines(s, name).into_iter().next())
        })
    };
    let theirs = at("header").and_then(|d| Digest::parse(&d));
    let their_serial = at("serial")
        .and_then(|n| n.parse::<u64>().ok())
        .unwrap_or(0);
    let Some(ours) = headers.get(&newest) else {
        return String::new();
    };
    // There, or ahead: it carries it on itself.
    if theirs == Some(newest) || their_serial >= ours.header.serial {
        return String::new();
    }
    for digest in missing(known, newest, theirs) {
        let Some(signed) = headers.get(&digest) else {
            return format!("header {digest} isn't kept here");
        };
        let content = if digest == newest && listed(&signed.header, member) {
            match contents.get(&signed.header.content.to_string()) {
                Some(content) => content.as_str(),
                None => return format!("its content {} isn't here", signed.header.content),
            }
        } else {
            ""
        };
        match peer.apply_envelope(&signed.text, content, &signed.signature, &signed.signer) {
            Ok((true, _)) => {}
            Ok((false, verdicts)) => {
                let why: Vec<String> = verdicts.into_iter().filter_map(|v| v.rejection).collect();
                // A header kept to walk by is taken, though it says so.
                if digest != newest && why.iter().all(|w| w.contains("is kept, waiting")) {
                    continue;
                }
                return format!(
                    "serial {} refused: {}",
                    signed.header.serial,
                    why.join("; ")
                );
            }
            Err(err) => return format!("serial {} not delivered: {err}", signed.header.serial),
        }
    }
    format!("brought to serial {}", ours.header.serial)
}

/// A kept header from its record, if whole and it parses: its text and
/// its signer exactly as the record holds them, which are the bytes the
/// signature is over.
fn signed(spec: &str) -> Option<Signed> {
    let read = store::Read::of(spec.as_bytes());
    let text = read.get("header")?.to_owned();
    let header = Header::parse(&text).ok()?;
    let signature = read.get("signature").and_then(unhex)?;
    let signer = read.get("signer")?.to_owned();
    Some(Signed {
        header,
        text,
        signature,
        signer,
    })
}

/// Every value of `name` in `spec`, in order.
fn lines(spec: &str, name: &str) -> Vec<String> {
    store::Read::of(spec.as_bytes())
        .all(name)
        .map(str::to_owned)
        .collect()
}

fn field(record: Option<store::Record>, name: &str) -> Option<String> {
    store::Read::of(&record?.spec).get(name).map(str::to_owned)
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    /// A header the intake keeps comes back as the very bytes it was signed
    /// as, its text and its signer each ending in a newline, so a member it
    /// is forwarded to checks the same signature.
    #[test]
    fn a_kept_header_is_forwarded_as_its_signed_bytes() {
        let header = envelope::Header {
            name: "resolver".to_owned(),
            serial: 2,
            parents: Vec::new(),
            members: None,
            except: Vec::new(),
            content: envelope::Digest::of(b"content"),
            waves: Some(2),
            soak: "10m".to_owned(),
            signer: "ops".to_owned(),
        };
        let text = header.encode();
        assert!(text.ends_with('\n'));
        let signer = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
        // The record as the intake writes it: three texts, YAML.
        let record = store::door::fields(
            vec![
                ("header".to_owned(), text.clone()),
                ("signature".to_owned(), "0a0b".to_owned()),
                ("signer".to_owned(), signer.to_owned()),
            ],
            Some("kernel".to_owned()),
            Vec::new(),
        )
        .to_bytes();
        let signed = super::signed(&String::from_utf8(record).unwrap()).unwrap();
        assert_eq!(signed.text, text);
        assert_eq!(signed.signer, signer);
        assert_eq!(signed.signature, vec![0x0a, 0x0b]);
        assert_eq!(signed.header, header);
    }
}
