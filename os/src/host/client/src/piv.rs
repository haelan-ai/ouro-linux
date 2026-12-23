// SPDX-License-Identifier: MPL-2.0

//! A YubiKey, or any PIV card, as a way into a sealed organization: the
//! file's key is wrapped to the card's key-agreement key (slot 9D, ECC
//! P-256), which never leaves the card. Wrapping needs only the card's
//! public key, read from the certificate in that slot; unwrapping needs
//! the card itself, its PIN and, as the card's policy says, a touch: the
//! card does the key agreement with the ephemeral key kept in the slot.
//!
//! cli speaks PIV's commands itself (NIST SP 800-73-4, and Yubico's
//! for the serial), through the computer's smart-card service, PC/SC
//! (`pcsc`, macOS's built in, Linux's pcsc-lite, Windows'), behind
//! [`Card`], so it's tested without a card.
//!
//! The slot's parameters: the card's serial (4 bytes), the card's slot
//! holding the key (1 byte), then the ephemeral
//! public key and the card's (each 65 bytes, uncompressed). The wrapping
//! key is HKDF-SHA256 of the shared secret, salted with [`SALT`], over
//! both public keys.

use aws_lc_rs::{
    agreement::{self, ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey},
    hkdf, rand,
};

use crate::seal::{FileKey, Kind, Slot};

/// PIV's application.
const AID: [u8; 5] = [0xa0, 0x00, 0x00, 0x03, 0x08];
/// The key-agreement slot: key management.
pub const SLOT: u8 = 0x9d;
/// ECC P-256, as PIV names it.
const P256: u8 = 0x11;
/// The certificate object of slot 9D.
const CERTIFICATE: [u8; 3] = [0x5f, 0xc1, 0x0b];
/// What the wrapping key is salted with.
const SALT: &[u8] = b"sealed organization, PIV";
/// An uncompressed P-256 point's length.
const POINT: usize = 65;

/// A card that answers commands: each APDU sent, the response, its
/// status words last.
pub trait Card {
    fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String>;
}

/// Sends `apdu`, follows a response in parts (`61 xx`), and gives the
/// data once the status is `90 00`.
fn exchange(card: &mut dyn Card, apdu: &[u8]) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    let mut response = card.transmit(apdu)?;
    loop {
        let (body, status) = response
            .split_at_checked(response.len().saturating_sub(2))
            .filter(|(_, status)| status.len() == 2)
            .ok_or("the card answered nothing")?;
        data.extend_from_slice(body);
        match (status[0], status[1]) {
            (0x90, 0x00) => return Ok(data),
            (0x61, more) => response = card.transmit(&[0x00, 0xc0, 0x00, 0x00, more])?,
            (0x63, retries) if retries & 0xf0 == 0xc0 => {
                return Err(format!(
                    "the PIN isn't the card's: {} tries left before it locks",
                    retries & 0x0f
                ));
            }
            (0x69, 0x83) => {
                return Err("the card's PIN is locked: unblock it with its PUK".to_owned());
            }
            (0x69, 0x82) => return Err("the card wants its PIN first".to_owned()),
            // Not found, or (as a YubiKey answers for an empty slot's
            // metadata) referenced data not found.
            (0x6a, 0x82 | 0x88) => {
                return Err("the card has no such key or object".to_owned());
            }
            (sw1, sw2) => return Err(format!("the card refused it ({sw1:02X}{sw2:02X})")),
        }
    }
}

/// A command: class 00, `ins`, `p1`, `p2`, then `data` with its length.
fn apdu(ins: u8, p1: u8, p2: u8, data: &[u8]) -> Vec<u8> {
    let mut apdu = vec![0x00, ins, p1, p2];
    if !data.is_empty() {
        apdu.push(data.len() as u8);
        apdu.extend_from_slice(data);
    }
    apdu
}

/// `tag`, its length in BER, then `value`.
fn tlv(tag: &[u8], value: &[u8]) -> Vec<u8> {
    let mut out = tag.to_vec();
    match value.len() {
        n if n < 0x80 => out.push(n as u8),
        n if n < 0x100 => out.extend([0x81, n as u8]),
        n => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend_from_slice(value);
    out
}

/// The value of the first `tag` (one byte) in `data`, and what follows.
fn find(data: &[u8], tag: u8) -> Option<&[u8]> {
    let mut rest = data;
    while let [found, after @ ..] = rest {
        let (length, after) = match after {
            [0x81, n, after @ ..] => (*n as usize, after),
            [0x82, a, b, after @ ..] => ((*a as usize) << 8 | *b as usize, after),
            [n, after @ ..] if *n < 0x80 => (*n as usize, after),
            _ => return None,
        };
        let (value, after) = after.split_at_checked(length)?;
        if *found == tag {
            return Some(value);
        }
        rest = after;
    }
    None
}

/// Selects PIV on `card`.
pub fn select(card: &mut dyn Card) -> Result<(), String> {
    exchange(card, &apdu(0xa4, 0x04, 0x00, &AID)).map(drop)
}

/// The card's serial, as Yubico's cards give it.
pub fn serial(card: &mut dyn Card) -> Result<u32, String> {
    let data = exchange(card, &[0x00, 0xf8, 0x00, 0x00])?;
    let bytes: [u8; 4] = data
        .get(..4)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or("the card's serial is malformed")?;
    Ok(u32::from_be_bytes(bytes))
}

/// Proves the PIN to the card, padded to 8 bytes as PIV takes it.
pub fn verify(card: &mut dyn Card, pin: &str) -> Result<(), String> {
    if pin.is_empty() || pin.len() > 8 {
        return Err("a PIV PIN is 1 to 8 characters".to_owned());
    }
    let mut padded = pin.as_bytes().to_vec();
    padded.resize(8, 0xff);
    exchange(card, &apdu(0x20, 0x00, 0x80, &padded)).map(drop)
}

/// The management key's slot, which authorizes generating keys.
const MANAGEMENT: u8 = 0x9b;
/// The factory management key, the same 24 bytes whatever its algorithm.
pub const DEFAULT_MANAGEMENT: [u8; 24] = [
    1, 2, 3, 4, 5, 6, 7, 8, 1, 2, 3, 4, 5, 6, 7, 8, 1, 2, 3, 4, 5, 6, 7, 8,
];
/// The retired key-management slots, where cli makes its keys: never
/// the four named ones, which other tools use.
const RETIRED: std::ops::RangeInclusive<u8> = 0x82..=0x95;
/// AES-128, AES-192 and AES-256, as PIV names a management key's
/// algorithm (Yubico's, firmware 5.4 on; 5.7 ships with AES-192).
const AES_128: u8 = 0x08;
const AES_192: u8 = 0x0a;
const AES_256: u8 = 0x0c;
/// 3DES, older YubiKeys' management key.
const TRIPLE_DES: u8 = 0x03;

/// What a card says of a slot (Yubico's metadata, firmware 5.3 on): its
/// tags' values, or `None` when the slot holds no key.
fn metadata(card: &mut dyn Card, slot: u8) -> Result<Option<Vec<u8>>, String> {
    match exchange(card, &[0x00, 0xf7, 0x00, slot]) {
        Ok(data) => Ok(Some(data)),
        Err(why) if why.contains("no such key") => Ok(None),
        Err(why) => Err(format!(
            concat!(
                "{why}: ",
                env!("CLI"),
                " needs a YubiKey with firmware 5.3 or later"
            ),
            why = why
        )),
    }
}

/// The card's firmware version, as Yubico's cards give it.
pub fn version(card: &mut dyn Card) -> Result<(u8, u8, u8), String> {
    match exchange(card, &[0x00, 0xfd, 0x00, 0x00])?.as_slice() {
        [major, minor, patch, ..] => Ok((*major, *minor, *patch)),
        _ => Err("the card's version is malformed".to_owned()),
    }
}

/// The firmware that deletes one key, which cli's keys need so none
/// is left behind.
const DELETES: (u8, u8, u8) = (5, 7, 0);

/// Refuses a card whose firmware can't delete one key.
pub fn deletes(card: &mut dyn Card) -> Result<(), String> {
    let found = version(card)?;
    if found < DELETES {
        let (major, minor, patch) = found;
        return Err(format!(
            concat!(
                "this YubiKey runs firmware {major}.{minor}.{patch}; ",
                env!("CLI"),
                " needs 5.7 or later, which can delete one key without resetting the card"
            ),
            major = major,
            minor = minor,
            patch = patch
        ));
    }
    Ok(())
}

/// A key in one of the card's retired slots: its slot, its public key,
/// an uncompressed point (empty for a key that isn't P-256), and whether
/// using it takes a touch.
#[derive(Debug, PartialEq)]
pub struct Held {
    pub slot: u8,
    pub public: Vec<u8>,
    pub touch: bool,
}

/// Every key in the card's retired slots, as its metadata says it.
pub fn keys(card: &mut dyn Card) -> Result<Vec<Held>, String> {
    let mut held = Vec::new();
    for slot in RETIRED {
        let Some(data) = metadata(card, slot)? else {
            continue;
        };
        // 02: its PIN and touch policies; 04: its public key, the point
        // under 86.
        let touch = find(&data, 0x02).is_some_and(|policy| policy.get(1).is_some_and(|t| *t >= 2));
        let public = find(&data, 0x04)
            .and_then(|key| find(key, 0x86))
            .filter(|point| point.len() == POINT)
            .map(<[u8]>::to_vec)
            .unwrap_or_default();
        held.push(Held {
            slot,
            public,
            touch,
        });
    }
    Ok(held)
}

/// Deletes the key in `slot` from the card (firmware 5.7 on: moved to
/// nowhere), once the management key is proved.
pub fn delete(card: &mut dyn Card, slot: u8) -> Result<(), String> {
    if !RETIRED.contains(&slot) {
        return Err(format!(
            concat!(
                "slot {slot:02X} isn't one ",
                env!("CLI"),
                " makes keys in: only 82 to 95"
            ),
            slot = slot
        ));
    }
    exchange(card, &apdu(0xf6, 0xff, slot, &[])).map(drop)
}

/// The first retired slot that holds no key.
pub fn empty_slot(card: &mut dyn Card) -> Result<u8, String> {
    for slot in RETIRED {
        if metadata(card, slot)?.is_none() {
            return Ok(slot);
        }
    }
    Err("every retired slot on this YubiKey holds a key".to_owned())
}

/// The PIN's and the PUK's slots, as the card's metadata names them.
const PIN: u8 = 0x80;
const PUK: u8 = 0x81;

/// Whether the card's PIN or PUK is still the factory one.
pub fn default_pin(card: &mut dyn Card) -> Result<bool, String> {
    for slot in [PIN, PUK] {
        let data = metadata(card, slot)?.unwrap_or_default();
        if find(&data, 0x05) == Some(&[0x01]) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the card's management key is still the factory one.
pub fn default_management(card: &mut dyn Card) -> Result<bool, String> {
    let data = metadata(card, MANAGEMENT)?.unwrap_or_default();
    Ok(find(&data, 0x05) == Some(&[0x01]))
}

/// Proves the management key `key` to the card, which lets keys be made:
/// the card sends a witness encrypted with it, cli decrypts it and
/// sends it back with a challenge, which the card encrypts in turn.
pub fn authenticate(card: &mut dyn Card, key: &[u8]) -> Result<(), String> {
    use aws_lc_rs::cipher::{
        self, DecryptingKey, DecryptionContext, EncryptingKey, UnboundCipherKey,
    };
    let data = metadata(card, MANAGEMENT)?.unwrap_or_default();
    let algorithm = find(&data, 0x01)
        .and_then(|kind| kind.first().copied())
        .unwrap_or(TRIPLE_DES);
    let (cipher, name, length) = match algorithm {
        AES_128 => (&cipher::AES_128, "AES-128", 16),
        AES_192 => (&cipher::AES_192, "AES-192", 24),
        AES_256 => (&cipher::AES_256, "AES-256", 32),
        TRIPLE_DES => {
            return Err(
                concat!("this YubiKey's management key uses 3DES, which ", env!("CLI"), " doesn't use: switch it to AES once with ykman piv access change-management-key -a AES256 --generate, then run this again")
                    .to_owned(),
            );
        }
        other => {
            return Err(format!(
                concat!(
                    "a management key of PIV algorithm {other:#04x}, which ",
                    env!("CLI"),
                    " doesn't speak"
                ),
                other = other
            ));
        }
    };
    // AES's block, whatever its key's length.
    let block = 16;
    if key.len() != length {
        return Err(format!(
            "this YubiKey's management key is {name}: {} hex digits, not {}",
            length * 2,
            key.len() * 2
        ));
    }
    let unbound = || {
        UnboundCipherKey::new(cipher, key).map_err(|_| "the management key is malformed".to_owned())
    };
    let step = tlv(&[0x7c], &tlv(&[0x80], &[]));
    let answer = exchange(card, &apdu(0x87, algorithm, MANAGEMENT, &step))?;
    let mut witness = find(&answer, 0x7c)
        .and_then(|inner| find(inner, 0x80))
        .filter(|witness| witness.len() == block)
        .ok_or("the card's witness is malformed")?
        .to_vec();
    DecryptingKey::ecb(unbound()?)
        .and_then(|key| key.decrypt(&mut witness, DecryptionContext::None).map(drop))
        .map_err(|_| "decrypting the card's witness failed".to_owned())?;
    let mut challenge = vec![0; block];
    rand::fill(&mut challenge).map_err(|_| "no randomness for a challenge")?;
    let step = tlv(
        &[0x7c],
        &[tlv(&[0x80], &witness), tlv(&[0x81], &challenge)].concat(),
    );
    let answer = exchange(card, &apdu(0x87, algorithm, MANAGEMENT, &step)).map_err(|_| {
        "the card refused the management key: it isn't the one this YubiKey holds".to_owned()
    })?;
    let mut expected = challenge;
    EncryptingKey::ecb(unbound()?)
        .and_then(|key| key.encrypt(&mut expected).map(drop))
        .map_err(|_| "encrypting the challenge failed".to_owned())?;
    match find(&answer, 0x7c).and_then(|inner| find(inner, 0x82)) {
        Some(proof) if proof == expected => Ok(()),
        _ => Err("the card didn't prove it holds the management key".to_owned()),
    }
}

/// Makes an ECC P-256 key in `slot` on the card, which never leaves it:
/// its PIN once a session and a touch each use. The public key.
pub fn generate(card: &mut dyn Card, slot: u8) -> Result<Vec<u8>, String> {
    const ONCE: u8 = 0x02;
    const ALWAYS: u8 = 0x02;
    let template = tlv(
        &[0xac],
        &[
            tlv(&[0x80], &[P256]),
            tlv(&[0xaa], &[ONCE]),
            tlv(&[0xab], &[ALWAYS]),
        ]
        .concat(),
    );
    let data = exchange(card, &apdu(0x47, 0x00, slot, &template))?;
    // 7F49, then the point under 86.
    let inner = data
        .strip_prefix(&[0x7f])
        .and_then(|rest| find(rest, 0x49))
        .ok_or("the card's new key is malformed")?;
    let point = find(inner, 0x86).ok_or("the card's new key is malformed")?;
    if point.len() != POINT {
        return Err("the card's new key isn't a P-256 point".to_owned());
    }
    Ok(point.to_vec())
}

/// Signs `digest`, a SHA-256, with the P-256 key in `slot`: ECDSA, in
/// DER, as the card makes it. The PIN must be proved this session, and
/// the card waits for a touch if its policy asks one.
pub fn sign(card: &mut dyn Card, slot: u8, digest: &[u8; 32]) -> Result<Vec<u8>, String> {
    let template = tlv(&[0x7c], &[tlv(&[0x82], &[]), tlv(&[0x81], digest)].concat());
    let answer = exchange(card, &apdu(0x87, P256, slot, &template))?;
    find(&answer, 0x7c)
        .and_then(|inner| find(inner, 0x82))
        .map(<[u8]>::to_vec)
        .ok_or_else(|| "the card's signature is malformed".to_owned())
}

/// The card's attestation of the key in `slot`, a certificate in DER that
/// its attestation key signed (Yubico's, firmware 4.3 on), which says the
/// key was made on the card. A key brought onto a card has none.
pub fn attest(card: &mut dyn Card, slot: u8) -> Result<Vec<u8>, String> {
    exchange(card, &[0x00, 0xf9, slot, 0x00])
}

/// The certificate of the card's attestation key, slot F9, in DER: what
/// an attestation is checked against, and which the card's maker signed.
pub fn attestation_issuer(card: &mut dyn Card) -> Result<Vec<u8>, String> {
    let data = exchange(
        card,
        &apdu(0xcb, 0x3f, 0xff, &tlv(&[0x5c], &[0x5f, 0xff, 0x01])),
    )?;
    find(&data, 0x53)
        .and_then(|object| find(object, 0x70))
        .map(<[u8]>::to_vec)
        .ok_or_else(|| "the card holds no attestation certificate".to_owned())
}

/// The public key of slot 9D, from the certificate there.
pub fn public_key(card: &mut dyn Card) -> Result<Vec<u8>, String> {
    let data = exchange(card, &apdu(0xcb, 0x3f, 0xff, &tlv(&[0x5c], &CERTIFICATE)))?;
    let object = find(&data, 0x53).ok_or("the card's certificate object is malformed")?;
    let certificate = find(object, 0x70).ok_or(
        "slot 9D holds no certificate: make its key with ykman piv keys generate -a ECCP256 9d, then a certificate for it",
    )?;
    let key =
        platform::release::public_key(certificate).ok_or("slot 9D's certificate is malformed")?;
    if key.len() != POINT || key[0] != 0x04 {
        return Err("slot 9D's key isn't ECC P-256: generate it with -a ECCP256".to_owned());
    }
    Ok(key)
}

/// The card's half of a key agreement with `peer`, an uncompressed P-256
/// point: what slot 9D's private key and `peer` share.
fn agree(card: &mut dyn Card, slot: u8, peer: &[u8]) -> Result<Vec<u8>, String> {
    let template = tlv(&[0x7c], &[tlv(&[0x82], &[]), tlv(&[0x85], peer)].concat());
    let data = exchange(card, &apdu(0x87, P256, slot, &template))?;
    find(&data, 0x7c)
        .and_then(|inner| find(inner, 0x82))
        .map(<[u8]>::to_vec)
        .ok_or_else(|| "the card's answer to the key agreement is malformed".to_owned())
}

/// The wrapping key from a shared secret and both public keys.
fn wrapping(shared: &[u8], ephemeral: &[u8], card: &[u8]) -> Result<[u8; 32], String> {
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, SALT).extract(shared);
    let info = [ephemeral, card];
    let mut key = [0; 32];
    prk.expand(&info, hkdf::HKDF_SHA256)
        .and_then(|okm| okm.fill(&mut key))
        .map_err(|_| "deriving the wrapping key failed".to_owned())?;
    Ok(key)
}

/// A way in for the card with `serial` and slot 9D's public key `card`:
/// `key` wrapped to it. Needs no card: only its public key.
pub fn slot(key: &FileKey, serial: u32, piv: u8, card: &[u8]) -> Result<Slot, String> {
    let ephemeral = EphemeralPrivateKey::generate(&ECDH_P256, &rand::SystemRandom::new())
        .map_err(|_| "making an ephemeral key failed")?;
    let public = ephemeral
        .compute_public_key()
        .map_err(|_| "making an ephemeral key failed")?
        .as_ref()
        .to_vec();
    let wrapping = agreement::agree_ephemeral(
        ephemeral,
        UnparsedPublicKey::new(&ECDH_P256, card),
        "the card's public key isn't a P-256 point".to_owned(),
        |shared| wrapping(shared, &public, card),
    )?;
    let mut parameters = serial.to_be_bytes().to_vec();
    parameters.push(piv);
    parameters.extend(&public);
    parameters.extend(card);
    key.wrapped_slot(
        Kind::Piv,
        &format!("yubikey {serial}"),
        parameters,
        &wrapping,
    )
}

/// The serial a card's slot is for.
pub fn serial_of(slot: &Slot) -> Option<u32> {
    (slot.kind == Kind::Piv)
        .then(|| slot.parameters.get(..4)?.try_into().ok())
        .flatten()
        .map(u32::from_be_bytes)
}

/// The file's key from `slot`, by `card`, whose PIN is proved already.
pub fn open(card: &mut dyn Card, slot: &Slot) -> Result<FileKey, String> {
    let parameters = slot.parameters.as_slice();
    if slot.kind != Kind::Piv || parameters.len() != 5 + 2 * POINT {
        return Err("not a card's slot".to_owned());
    }
    let piv = parameters[4];
    let (ephemeral, card_key) = parameters[5..].split_at(POINT);
    let shared = agree(card, piv, ephemeral)?;
    let wrapping = wrapping(&shared, ephemeral, card_key)?;
    FileKey::from_wrapping(slot, &wrapping)
        .ok_or_else(|| "the card's key doesn't open it".to_owned())
}

/// The computer's smart-card readers, through PC/SC: the first card that
/// answers as PIV, or the one with `serial`.
pub struct Reader(pcsc::Card);

impl Reader {
    pub fn open(serial: Option<u32>) -> Result<(Self, u32), String> {
        let context = pcsc::Context::establish(pcsc::Scope::User).map_err(|err| {
            format!("the computer's smart-card service ({err}): on Linux, start pcscd")
        })?;
        let readers = context
            .list_readers_owned()
            .map_err(|err| format!("listing smart-card readers: {err}"))?;
        if readers.is_empty() {
            return Err("no YubiKey is plugged in".to_owned());
        }
        for name in readers {
            let Ok(card) = context.connect(&name, pcsc::ShareMode::Shared, pcsc::Protocols::ANY)
            else {
                continue;
            };
            let mut reader = Reader(card);
            if select(&mut reader).is_err() {
                continue;
            }
            let Ok(found) = self::serial(&mut reader) else {
                continue;
            };
            if serial.is_none_or(|wanted| wanted == found) {
                return Ok((reader, found));
            }
        }
        Err(match serial {
            Some(serial) => format!("YubiKey {serial} isn't plugged in"),
            None => "no plugged-in card answers as PIV".to_owned(),
        })
    }
}

impl Card for Reader {
    fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
        let mut buffer = vec![0; pcsc::MAX_BUFFER_SIZE];
        self.0
            .transmit(apdu, &mut buffer)
            .map(<[u8]>::to_vec)
            .map_err(|err| format!("talking to the card: {err}"))
    }
}

#[cfg(test)]
mod tests {
    use aws_lc_rs::agreement::PrivateKey;

    use super::*;
    use crate::seal;

    /// A card in software: its PIN, its 9D key, and the commands it's
    /// sent.
    struct Fake {
        pin: &'static str,
        verified: bool,
        key: PrivateKey,
    }

    impl Card for Fake {
        fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
            let ok = |mut data: Vec<u8>| {
                data.extend([0x90, 0x00]);
                Ok(data)
            };
            match apdu {
                [0x00, 0xa4, 0x04, 0x00, 5, aid @ ..] if aid == AID => ok(Vec::new()),
                [0x00, 0xf8, 0x00, 0x00] => ok(vec![0x00, 0x12, 0xd6, 0x87]),
                [0x00, 0x20, 0x00, 0x80, 8, pin @ ..] => {
                    let mut wanted = self.pin.as_bytes().to_vec();
                    wanted.resize(8, 0xff);
                    self.verified = pin == wanted;
                    Ok(if self.verified {
                        vec![0x90, 0x00]
                    } else {
                        vec![0x63, 0xc2]
                    })
                }
                [0x00, 0x87, P256, 0x82, _, template @ ..] if self.verified => {
                    let peer = find(find(template, 0x7c).unwrap(), 0x85).unwrap();
                    let shared = agreement::agree(
                        &self.key,
                        UnparsedPublicKey::new(&ECDH_P256, peer),
                        (),
                        |shared| Ok(shared.to_vec()),
                    )
                    .unwrap();
                    ok(tlv(&[0x7c], &tlv(&[0x82], &shared)))
                }
                [0x00, 0x87, ..] => Ok(vec![0x69, 0x82]),
                _ => Ok(vec![0x6d, 0x00]),
            }
        }
    }

    #[test]
    fn a_card_opens_what_was_wrapped_to_its_key_and_nothing_else_does() {
        let mut card = Fake {
            pin: "123456",
            verified: false,
            key: PrivateKey::generate(&ECDH_P256).unwrap(),
        };
        let public = card.key.compute_public_key().unwrap().as_ref().to_vec();
        select(&mut card).unwrap();
        let serial = serial(&mut card).unwrap();
        assert_eq!(serial, 1_234_567);

        let key = FileKey::new().unwrap();
        let slot = slot(&key, serial, 0x82, &public).unwrap();
        assert_eq!(serial_of(&slot), Some(serial));
        let files: seal::Files = [("admin.pki".to_owned(), b"credentials".to_vec())].into();
        let sealed = seal::seal(&key, std::slice::from_ref(&slot), &files).unwrap();

        // No PIN, no key agreement.
        assert!(open(&mut card, &slot).unwrap_err().contains("PIN"));
        assert!(
            verify(&mut card, "000000")
                .unwrap_err()
                .contains("2 tries left")
        );
        verify(&mut card, "123456").unwrap();
        let opened = open(&mut card, &slot).unwrap();
        assert_eq!(seal::open(&opened, &sealed).unwrap(), files);

        // Another card's key doesn't open it.
        let mut other = Fake {
            pin: "123456",
            verified: true,
            key: PrivateKey::generate(&ECDH_P256).unwrap(),
        };
        assert!(open(&mut other, &slot).is_err());
    }

    /// A card that only makes keys, behind a management key (the factory
    /// AES-192 one unless changed), with slot 82 taken.
    struct Maker {
        witness: Vec<u8>,
        authenticated: bool,
        /// Its management key's algorithm, as PIV names it, and the key.
        management: (u8, Vec<u8>),
        /// Its retired slots' keys, by slot.
        keys: std::collections::BTreeMap<u8, Vec<u8>>,
        version: [u8; 3],
    }

    impl Maker {
        fn new(version: [u8; 3]) -> Self {
            Self {
                witness: vec![7; 16],
                authenticated: false,
                management: (AES_192, DEFAULT_MANAGEMENT.to_vec()),
                keys: [(0x82, vec![4; POINT])].into(),
                version,
            }
        }
    }

    impl Card for Maker {
        fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
            use aws_lc_rs::cipher::{
                DecryptingKey, DecryptionContext, EncryptingKey, UnboundCipherKey,
            };
            let (algorithm, management) = self.management.clone();
            let cipher = match algorithm {
                AES_128 => &aws_lc_rs::cipher::AES_128,
                AES_192 => &aws_lc_rs::cipher::AES_192,
                _ => &aws_lc_rs::cipher::AES_256,
            };
            let key = || UnboundCipherKey::new(cipher, &management).unwrap();
            let ok = |mut data: Vec<u8>| {
                data.extend([0x90, 0x00]);
                Ok(data)
            };
            match apdu {
                [0x00, 0xf7, 0x00, MANAGEMENT] => {
                    let default = u8::from(management == DEFAULT_MANAGEMENT);
                    ok([tlv(&[0x01], &[algorithm]), tlv(&[0x05], &[default])].concat())
                }
                [0x00, 0xf7, 0x00, slot] => match self.keys.get(slot) {
                    Some(point) => ok([
                        tlv(&[0x01], &[P256]),
                        tlv(&[0x02], &[0x02, 0x02]),
                        tlv(&[0x04], &tlv(&[0x86], point)),
                    ]
                    .concat()),
                    None => Ok(vec![0x6a, 0x88]), // as a YubiKey answers: referenced data not found
                },
                [0x00, 0xfd, 0x00, 0x00] => ok(self.version.to_vec()),
                [0x00, 0xf6, 0xff, slot] if self.authenticated && self.version >= [5, 7, 0] => {
                    match self.keys.remove(slot) {
                        Some(_) => ok(Vec::new()),
                        None => Ok(vec![0x6a, 0x82]),
                    }
                }
                [0x00, 0xf6, ..] if self.version < [5, 7, 0] => Ok(vec![0x6d, 0x00]),
                [0x00, 0xf6, ..] => Ok(vec![0x69, 0x82]),
                [0x00, 0x87, sent, MANAGEMENT, _, template @ ..] if *sent == algorithm => {
                    let inner = find(template, 0x7c).unwrap();
                    match (find(inner, 0x80), find(inner, 0x81)) {
                        (Some([]), None) => {
                            let mut sealed = self.witness.clone();
                            EncryptingKey::ecb(key())
                                .unwrap()
                                .encrypt(&mut sealed)
                                .unwrap();
                            ok(tlv(&[0x7c], &tlv(&[0x80], &sealed)))
                        }
                        (Some(witness), Some(challenge)) if witness == self.witness => {
                            self.authenticated = true;
                            let mut proof = challenge.to_vec();
                            EncryptingKey::ecb(key())
                                .unwrap()
                                .encrypt(&mut proof)
                                .unwrap();
                            let _ = DecryptingKey::ecb(key()).map(|_| DecryptionContext::None);
                            ok(tlv(&[0x7c], &tlv(&[0x82], &proof)))
                        }
                        _ => Ok(vec![0x69, 0x82]),
                    }
                }
                [0x00, 0x47, 0x00, slot, _, template @ ..] if self.authenticated => {
                    let policy = find(template, 0xac).unwrap();
                    assert_eq!(find(policy, 0x80), Some(&[P256][..]));
                    assert_eq!(*slot, 0x83);
                    let point = PrivateKey::generate(&ECDH_P256)
                        .unwrap()
                        .compute_public_key()
                        .unwrap()
                        .as_ref()
                        .to_vec();
                    self.keys.insert(*slot, point.clone());
                    ok([&[0x7f][..], &tlv(&[0x49], &tlv(&[0x86], &point))].concat())
                }
                _ => Ok(vec![0x6d, 0x00]),
            }
        }
    }

    #[test]
    fn management_keys_are_named_as_yubico_names_them() {
        // yubikit's MANAGEMENT_KEY_TYPE, and NIST SP 800-78's numbers.
        assert_eq!(
            [TRIPLE_DES, AES_128, AES_192, AES_256],
            [0x03, 0x08, 0x0a, 0x0c]
        );
    }

    #[test]
    fn an_aes_256_management_key_is_proved_and_a_short_one_refused() {
        let mut card = Maker::new([5, 8, 0]);
        card.management = (AES_256, vec![9; 32]);
        assert!(!default_management(&mut card).unwrap());
        let refused = authenticate(&mut card, &DEFAULT_MANAGEMENT).unwrap_err();
        assert!(refused.contains("AES-256: 64 hex digits"), "{refused}");
        assert!(authenticate(&mut card, &[8; 32]).is_err());
        authenticate(&mut card, &[9; 32]).unwrap();
        assert!(card.authenticated);
    }

    #[test]
    fn a_key_is_made_in_an_empty_slot_behind_the_management_key() {
        let mut card = Maker::new([5, 7, 1]);
        assert!(default_management(&mut card).unwrap());
        let slot = empty_slot(&mut card).unwrap();
        assert_eq!(slot, 0x83);
        assert!(generate(&mut card, slot).is_err());
        assert!(authenticate(&mut card, &[9; 24]).is_err());
        authenticate(&mut card, &DEFAULT_MANAGEMENT).unwrap();
        assert_eq!(generate(&mut card, slot).unwrap().len(), POINT);
    }

    #[test]
    fn a_key_is_listed_and_deleted_alone_on_firmware_that_can() {
        let mut card = Maker::new([5, 7, 1]);
        deletes(&mut card).unwrap();
        authenticate(&mut card, &DEFAULT_MANAGEMENT).unwrap();
        let made = generate(&mut card, 0x83).unwrap();
        let held = keys(&mut card).unwrap();
        assert_eq!(
            held.iter().map(|key| key.slot).collect::<Vec<_>>(),
            [0x82, 0x83]
        );
        assert_eq!(held[1].public, made);
        assert!(held[1].touch);
        assert!(delete(&mut card, 0x9d).is_err());
        delete(&mut card, 0x82).unwrap();
        assert_eq!(keys(&mut card).unwrap().len(), 1);
        // Taken already: nothing there.
        assert!(delete(&mut card, 0x82).is_err());

        let mut older = Maker::new([5, 4, 3]);
        let refused = deletes(&mut older).unwrap_err();
        assert!(refused.contains("firmware 5.4.3") && refused.contains("5.7"));
    }

    #[test]
    fn lengths_read_as_they_were_written() {
        for n in [0usize, 5, 127, 128, 255, 256, 1000] {
            let value = vec![7; n];
            let encoded = tlv(&[0x53], &value);
            assert_eq!(find(&encoded, 0x53), Some(value.as_slice()));
        }
        assert_eq!(find(&[0x53, 0x05, 1], 0x53), None);
    }
}
