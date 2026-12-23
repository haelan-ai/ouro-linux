// SPDX-License-Identifier: MPL-2.0

//! Transfer an existing checkpoint to a new installation. The installer
//! writes the predecessor into the first apply's wrapper, outside its
//! signed documents. Trust extends the TPM with a commitment to the exact
//! resulting slot. Nothing on disk by itself authorizes a new history.

use protocol::history::{Hash, extend};

use super::{Apply, Slot, encode, encode_applies};

const PREFIX: &str = "---\ninstallation: ";

/// The installed config is reusable. Authority to replace a history is
/// separate and bound to the approved install-mode TLS session key, the
/// selected disk and the bytes of this request.
pub struct Request<'a> {
    pub code: &'a str,
    pub disk: &'a str,
    pub state: Option<u64>,
    pub erase: bool,
    pub manifest: &'a [u8],
    pub identity: &'a [u8],
    pub config: &'a str,
}

impl Request<'_> {
    /// Length-independent components in fixed order, separated from
    /// config documents by a binary domain tag.
    pub fn message(&self) -> Vec<u8> {
        let mut bytes = b"node install approval v1\0".to_vec();
        for part in [
            self.code.as_bytes(),
            self.disk.as_bytes(),
            self.manifest,
            self.identity,
            self.config.as_bytes(),
        ] {
            bytes.extend_from_slice(&Hash::of(part).0);
        }
        bytes.push(u8::from(self.erase));
        bytes.push(u8::from(self.state.is_some()));
        bytes.extend_from_slice(&self.state.unwrap_or_default().to_be_bytes());
        bytes
    }
}

const APPROVAL: &str = "install-approval-v1 ";

/// The extra signature travels with the request and never becomes an apply.
pub fn approved(config: &str, signature: &[u8]) -> String {
    let hex: String = signature.iter().map(|b| format!("{b:02x}")).collect();
    format!("{APPROVAL}{hex}\n{config}")
}

pub fn unpack(text: &str) -> Result<(Option<Vec<u8>>, &str), String> {
    let Some(wrapped) = text.strip_prefix(APPROVAL) else {
        return Ok((None, text));
    };
    let (hex, config) = wrapped.split_once('\n').ok_or("missing approved config")?;
    let signature = super::unhex(hex)
        .filter(|s| !s.is_empty())
        .ok_or("invalid install approval")?;
    Ok((Some(signature), config))
}

/// Build the first slot from the verified applies. Include the identity
/// issued for this install so even identical configs name distinct installs.
pub fn prepare(
    applies: &[Apply],
    certificate: &str,
    before: [u8; 32],
) -> Result<(String, [u8; 32]), String> {
    let text = encode_applies(applies);
    let body = text.strip_prefix("---\n").ok_or("missing first apply")?;
    let text = format!(
        "{PREFIX}{} {}\n{body}",
        Hash(before),
        Hash::of(certificate.as_bytes())
    );
    let slot = Hash::of(&encode(1, &text));
    Ok((text, slot.0))
}

/// Trust chooses the domain. An installer cannot supply a change or boot
/// frame digest in place of the installation commitment.
pub fn commitment(before: [u8; 32], slot: [u8; 32]) -> ([u8; 32], [u8; 32]) {
    let digest = Hash::of(format!("installation v1 {}", Hash(slot)).as_bytes());
    (digest.0, extend(before, &digest))
}

/// The checkpoint that would authorize this exact generation-one slot.
/// The caller must compare it to the live TPM and require an empty history.
pub fn checkpoint(slot: &Slot) -> Option<[u8; 32]> {
    if slot.generation != 1 {
        return None;
    }
    let line = slot.text.strip_prefix(PREFIX)?.lines().next()?;
    let (before, identity) = line.split_once(' ')?;
    Hash::parse(identity)?;
    let hash = Hash::of(&encode(slot.generation, &slot.text));
    Some(commitment(Hash::parse(before)?.0, hash.0).1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_approval_only_covers_the_current_install() {
        let request = Request {
            code: "one",
            disk: "a",
            state: None,
            erase: false,
            manifest: b"release",
            identity: b"identity",
            config: "first",
        };
        let message = request.message();
        for other in [
            Request {
                code: "two",
                ..request
            },
            Request {
                disk: "b",
                ..request
            },
            Request {
                state: Some(0),
                ..request
            },
            Request {
                erase: true,
                ..request
            },
            Request {
                manifest: b"other",
                ..request
            },
            Request {
                identity: b"other",
                ..request
            },
            Request {
                config: "other",
                ..request
            },
        ] {
            assert_ne!(message, other.message());
        }
        let sent = approved("first", &[1, 2]);
        assert_eq!(unpack(&sent).unwrap(), (Some(vec![1, 2]), "first"));
        assert!(unpack("install-approval-v1 x\nfirst").is_err());
        assert_eq!(unpack("first").unwrap(), (None, "first"));
    }

    #[test]
    fn only_the_synced_first_slot_reconstructs_the_commitment() {
        let applies =
            super::super::decode_applies("---\ndocuments: signed\nsignature: 42\n").unwrap();
        let before = [4; 32];
        let (text, hash) = prepare(&applies, "certificate", before).unwrap();
        assert_eq!(super::super::decode_applies(&text).unwrap(), applies);
        let (digest, expected) = commitment(before, hash);
        assert_ne!(digest, hash);
        assert_ne!(expected, before);
        assert_ne!(expected, commitment([0; 32], hash).1);
        let mut slot = super::super::decode(&encode(1, &text)).unwrap();
        assert_eq!(checkpoint(&slot), Some(expected));
        slot.generation = 2;
        assert_eq!(checkpoint(&slot), None);
        slot.generation = 1;
        slot.text = encode_applies(&applies);
        assert_eq!(checkpoint(&slot), None);
        slot.text = text.replace("signed", "changed");
        assert_ne!(checkpoint(&slot), Some(expected));
        slot.text = prepare(&applies, "other", before).unwrap().0;
        assert_ne!(checkpoint(&slot), Some(expected));
        slot.text = prepare(&applies, "certificate", [8; 32]).unwrap().0;
        assert_ne!(checkpoint(&slot), Some(expected));
    }
}
