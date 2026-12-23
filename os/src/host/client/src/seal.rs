// SPDX-License-Identifier: MPL-2.0

//! An organization's secrets in one sealed file: its private keys, the
//! person's credentials and signer, the nodes it knows and what they've
//! handed out, encrypted together, so a stolen laptop or a backup gives
//! nothing away. What's public, its certificates and releases, stays
//! beside it as plain files, which their signatures already vouch for.
//!
//! One random key, the file's, encrypts everything (AES-256-GCM, its
//! header as associated data, so no slot can be swapped or dropped
//! unseen); each way in, a slot, wraps that key: a phrase, stretched by
//! PBKDF2-HMAC-SHA256 ([`ROUNDS`]), such as the recovery key shown once
//! at sealing, and later each enrolled YubiKey. So a way in is added or
//! taken away without encrypting the rest again, and any one opens it.
//!
//! The file: [`MAGIC`], a version byte, the slots (a count, then each: its
//! kind, its label, its parameters and the wrapped key, each length
//! first), then a nonce and the sealed archive: each file's path and
//! bytes, length first, in order.

use std::collections::BTreeMap;

use aws_lc_rs::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    pbkdf2, rand,
};

/// What a sealed file starts with.
pub const MAGIC: &[u8; 8] = b"NODESEAL";
/// The format's version.
const VERSION: u8 = 1;
/// PBKDF2's rounds for a phrase: OWASP's for HMAC-SHA256.
pub const ROUNDS: u32 = 600_000;
/// The file key's length.
const KEY: usize = 32;

/// A way in: something that unwraps the file's key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    /// What opens it.
    pub kind: Kind,
    /// What a person calls it, such as `recovery` or a YubiKey's serial.
    pub label: String,
    /// What the kind needs besides the secret: a phrase's salt and rounds.
    pub parameters: Vec<u8>,
    /// The file's key, sealed to this way in: nonce, then sealed bytes.
    pub wrapped: Vec<u8>,
}

/// The kinds of way in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A phrase a person types or keeps, stretched by PBKDF2.
    Phrase = 1,
    /// A PIV card's key-agreement key, such as a YubiKey's (`crate::piv`).
    Piv = 2,
}

impl Kind {
    fn from(byte: u8) -> Option<Self> {
        match byte {
            1 => Some(Self::Phrase),
            2 => Some(Self::Piv),
            _ => None,
        }
    }
}

/// The file's key: made once, when an organization is first sealed.
pub struct FileKey([u8; KEY]);

/// Never shows the key.
impl std::fmt::Debug for FileKey {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("FileKey(••••••)")
    }
}

impl FileKey {
    /// A new random one.
    pub fn new() -> Result<Self, String> {
        let mut key = [0; KEY];
        rand::fill(&mut key).map_err(|_| "no randomness for the file's key".to_owned())?;
        Ok(Self(key))
    }

    /// The key as hex, to hand to the holder that keeps the organization
    /// open, over a pipe, never a file.
    pub fn export(&self) -> String {
        self.0.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// The key [`export`](Self::export) gave.
    pub fn import(hex: &str) -> Option<Self> {
        let hex = hex.trim();
        if hex.len() != KEY * 2 {
            return None;
        }
        let mut key = [0; KEY];
        for (at, byte) in key.iter_mut().enumerate() {
            *byte = u8::from_str_radix(hex.get(at * 2..at * 2 + 2)?, 16).ok()?;
        }
        Some(Self(key))
    }

    /// A way in by `phrase`, called `label`.
    pub fn phrase_slot(&self, label: &str, phrase: &str) -> Result<Slot, String> {
        let mut salt = [0; 16];
        rand::fill(&mut salt).map_err(|_| "no randomness for a salt".to_owned())?;
        let mut parameters = salt.to_vec();
        parameters.extend(ROUNDS.to_be_bytes());
        let wrapping = stretch(phrase, &parameters)?;
        Ok(Slot {
            kind: Kind::Phrase,
            label: label.to_owned(),
            wrapped: seal_with(&wrapping, label.as_bytes(), &self.0)?,
            parameters,
        })
    }

    /// A way in of `kind`, called `label`, with `parameters`: the file's key
    /// wrapped with `wrapping`, which that way in derives again.
    pub fn wrapped_slot(
        &self,
        kind: Kind,
        label: &str,
        parameters: Vec<u8>,
        wrapping: &[u8; KEY],
    ) -> Result<Slot, String> {
        Ok(Slot {
            kind,
            label: label.to_owned(),
            wrapped: seal_with(wrapping, label.as_bytes(), &self.0)?,
            parameters,
        })
    }

    /// The file's key, unwrapped from `slot` with `wrapping`; `None` if it
    /// isn't the one.
    pub fn from_wrapping(slot: &Slot, wrapping: &[u8; KEY]) -> Option<Self> {
        let key = open_with(wrapping, slot.label.as_bytes(), &slot.wrapped)?;
        Some(Self(key.try_into().ok()?))
    }

    /// The file's key, unwrapped from `slot` by `phrase`; `None` if the
    /// phrase isn't the one.
    pub fn from_phrase(slot: &Slot, phrase: &str) -> Option<Self> {
        if slot.kind != Kind::Phrase {
            return None;
        }
        let wrapping = stretch(phrase, &slot.parameters).ok()?;
        let key = open_with(&wrapping, slot.label.as_bytes(), &slot.wrapped)?;
        Some(Self(key.try_into().ok()?))
    }
}

/// A phrase stretched to a wrapping key, by the salt and rounds in
/// `parameters`.
fn stretch(phrase: &str, parameters: &[u8]) -> Result<[u8; KEY], String> {
    let (salt, rounds) = parameters
        .split_at_checked(16)
        .filter(|(_, rounds)| rounds.len() == 4)
        .ok_or("a phrase's slot is malformed")?;
    let rounds = u32::from_be_bytes(rounds.try_into().map_err(|_| "malformed rounds")?);
    let rounds = std::num::NonZeroU32::new(rounds).ok_or("a phrase's slot has no rounds")?;
    let mut key = [0; KEY];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        rounds,
        salt,
        phrase.as_bytes(),
        &mut key,
    );
    Ok(key)
}

/// `plain` sealed with `key` under a random nonce, `aad` bound in:
/// the nonce, then the sealed bytes and tag.
fn seal_with(key: &[u8; KEY], aad: &[u8], plain: &[u8]) -> Result<Vec<u8>, String> {
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).map_err(|_| "a bad key")?);
    let mut nonce = [0; NONCE_LEN];
    rand::fill(&mut nonce).map_err(|_| "no randomness for a nonce".to_owned())?;
    let mut sealed = plain.to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(aad),
        &mut sealed,
    )
    .map_err(|_| "sealing failed".to_owned())?;
    let mut out = nonce.to_vec();
    out.extend(sealed);
    Ok(out)
}

/// What [`seal_with`] sealed, if `key` and `aad` are the ones.
fn open_with(key: &[u8; KEY], aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).ok()?);
    let (nonce, sealed) = sealed.split_at_checked(NONCE_LEN)?;
    let mut sealed = sealed.to_vec();
    let plain = key
        .open_in_place(
            Nonce::try_assume_unique_for_key(nonce).ok()?,
            Aad::from(aad),
            &mut sealed,
        )
        .ok()?;
    Some(plain.to_vec())
}

/// The files, by path within the organization's folder.
pub type Files = BTreeMap<String, Vec<u8>>;

/// `files` sealed with `key`, opened by any of `slots`.
pub fn seal(key: &FileKey, slots: &[Slot], files: &Files) -> Result<Vec<u8>, String> {
    let header = header(slots)?;
    let mut archive = Vec::new();
    for (path, bytes) in files {
        put(&mut archive, path.as_bytes())?;
        put(&mut archive, bytes)?;
    }
    let mut out = header.clone();
    out.extend(seal_with(&key.0, &header, &archive)?);
    Ok(out)
}

/// The slots of a sealed file, to pick a way in.
pub fn slots(sealed: &[u8]) -> Result<Vec<Slot>, String> {
    read_header(sealed).map(|(slots, _)| slots)
}

/// The files `sealed` holds, opened with `key`.
pub fn open(key: &FileKey, sealed: &[u8]) -> Result<Files, String> {
    let (_, at) = read_header(sealed)?;
    let (header, body) = sealed.split_at(at);
    let archive = open_with(&key.0, header, body)
        .ok_or("the file doesn't open with that key, or was changed")?;
    let mut files = Files::new();
    let mut rest = archive.as_slice();
    while !rest.is_empty() {
        let path = take(&mut rest).ok_or("the archive is cut short")?;
        let bytes = take(&mut rest).ok_or("the archive is cut short")?;
        let path = String::from_utf8(path.to_vec()).map_err(|_| "a path isn't text")?;
        files.insert(path, bytes.to_vec());
    }
    Ok(files)
}

fn header(slots: &[Slot]) -> Result<Vec<u8>, String> {
    let mut header = MAGIC.to_vec();
    header.push(VERSION);
    header.push(u8::try_from(slots.len()).map_err(|_| "too many ways in")?);
    for slot in slots {
        header.push(slot.kind as u8);
        put(&mut header, slot.label.as_bytes())?;
        put(&mut header, &slot.parameters)?;
        put(&mut header, &slot.wrapped)?;
    }
    Ok(header)
}

/// The slots, and where the sealed body starts.
fn read_header(sealed: &[u8]) -> Result<(Vec<Slot>, usize), String> {
    let malformed = || "this isn't a sealed organization, or it's damaged".to_owned();
    let rest = sealed
        .strip_prefix(MAGIC.as_slice())
        .ok_or_else(malformed)?;
    let (&version, rest) = rest.split_first().ok_or_else(malformed)?;
    if version != VERSION {
        return Err(format!(
            concat!(
                "a sealed file of version {version}, which this ",
                env!("CLI"),
                " doesn't read"
            ),
            version = version
        ));
    }
    let (&count, mut rest) = rest.split_first().ok_or_else(malformed)?;
    let mut slots = Vec::new();
    for _ in 0..count {
        let (&kind, after) = rest.split_first().ok_or_else(malformed)?;
        rest = after;
        let label = take(&mut rest).ok_or_else(malformed)?;
        let parameters = take(&mut rest).ok_or_else(malformed)?;
        let wrapped = take(&mut rest).ok_or_else(malformed)?;
        // A kind this cli doesn't know is skipped, not refused: a
        // newer one may have added a way in.
        if let Some(kind) = Kind::from(kind) {
            slots.push(Slot {
                kind,
                label: String::from_utf8_lossy(label).into_owned(),
                parameters: parameters.to_vec(),
                wrapped: wrapped.to_vec(),
            });
        }
    }
    Ok((slots, sealed.len() - rest.len()))
}

/// `bytes`, its length first, as four bytes.
fn put(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), String> {
    let length = u32::try_from(bytes.len()).map_err(|_| "a file over 4 GiB")?;
    out.extend(length.to_be_bytes());
    out.extend(bytes);
    Ok(())
}

/// What [`put`] wrote, taken off the front of `rest`.
fn take<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (length, after) = rest.split_at_checked(4)?;
    let length = u32::from_be_bytes(length.try_into().ok()?) as usize;
    let (bytes, after) = after.split_at_checked(length)?;
    *rest = after;
    Some(bytes)
}

/// A recovery key: 160 random bits, as 32 letters and digits in groups of
/// four, the alphabet without look-alikes, as the node's phrase is.
pub fn recovery_key() -> Result<String, String> {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut bytes = [0u8; 20];
    rand::fill(&mut bytes).map_err(|_| "no randomness for a recovery key".to_owned())?;
    let mut bits = 0u64;
    let mut held = 0;
    let mut letters = String::new();
    for byte in bytes {
        bits = bits << 8 | u64::from(byte);
        held += 8;
        while held >= 5 {
            held -= 5;
            letters.push(ALPHABET[(bits >> held & 31) as usize] as char);
        }
    }
    let groups: Vec<&str> = letters
        .as_bytes()
        .chunks(4)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or_default())
        .collect();
    Ok(groups.join("-"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fewer rounds, so the tests are quick: the slot says how many.
    fn quick(key: &FileKey, label: &str, phrase: &str) -> Slot {
        let mut slot = key.phrase_slot(label, phrase).unwrap();
        slot.parameters.truncate(16);
        slot.parameters.extend(1000u32.to_be_bytes());
        let wrapping = stretch(phrase, &slot.parameters).unwrap();
        slot.wrapped = seal_with(&wrapping, label.as_bytes(), &key.0).unwrap();
        slot
    }

    #[test]
    fn any_way_in_opens_it_and_nothing_else_does() {
        let key = FileKey::new().unwrap();
        let slots = [
            quick(&key, "passphrase", "correct horse"),
            quick(&key, "recovery", "ABCD-EFGH"),
        ];
        let files: Files = [
            ("admin.pki".to_owned(), b"credentials".to_vec()),
            ("private/db.key".to_owned(), b"a key".to_vec()),
        ]
        .into_iter()
        .collect();
        let sealed = seal(&key, &slots, &files).unwrap();
        assert!(!sealed.windows(5).any(|window| window == b"a key"));

        let read = super::slots(&sealed).unwrap();
        assert_eq!(read, slots);
        for (slot, phrase) in [(&read[0], "correct horse"), (&read[1], "ABCD-EFGH")] {
            let opened = FileKey::from_phrase(slot, phrase).unwrap();
            assert_eq!(open(&opened, &sealed).unwrap(), files);
        }
        assert!(FileKey::from_phrase(&read[0], "wrong").is_none());

        // A slot swapped or a byte changed, and it doesn't open.
        let mut changed = sealed.clone();
        let last = changed.len() - 1;
        changed[last] ^= 1;
        assert!(open(&key, &changed).is_err());
        let fewer = seal(&key, &slots[..1], &files).unwrap();
        let mut spliced = header(&slots).unwrap();
        spliced.extend(&fewer[header(&slots[..1]).unwrap().len()..]);
        assert!(open(&key, &spliced).is_err());
    }

    #[test]
    fn a_recovery_key_reads_as_groups_of_four() {
        let key = recovery_key().unwrap();
        assert_eq!(key.len(), 39);
        assert!(key.split('-').all(|group| group.len() == 4));
        assert_ne!(key, recovery_key().unwrap());
    }
}
