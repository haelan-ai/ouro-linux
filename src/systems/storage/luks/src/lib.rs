// SPDX-License-Identifier: MPL-2.0

//! LUKS2, the standard on-disk format for an encrypted Linux partition, so
//! a disk the node encrypts opens with `cryptsetup` too.
//!
//! A LUKS2 partition starts with its header, twice (at 0 and at
//! [`METADATA`]): a 4 KiB binary part, then JSON saying how the rest is
//! laid out and encrypted. Then the keyslot area: the volume key, split
//! into 4000 stripes that all have to be read to get it back (the
//! anti-forensic split), encrypted with a key derived from a passphrase.
//! Then the data, which dm-crypt encrypts with the volume key, from
//! [`DATA`].
//!
//! Here the passphrase is what the TPM unseals, so the node is the only
//! thing that can open its partitions. One keyslot, PBKDF2 over SHA-256
//! (the passphrase is 64 random bytes, so a slow KDF buys nothing), and
//! AES-256 in XTS mode for the keyslot and the data: 512-bit XTS keys,
//! which stay strong against quantum search. The kernel does every hash
//! and cipher, through `platform::syscall::crypto`.

mod json;

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
};

use json::Value;
use platform::syscall::crypto::{Cipher, Hash};

/// Where the second copy of the header starts, and how long each is.
pub const METADATA: u64 = 16 << 10;
/// Where the keyslot area starts, after both headers.
const KEYSLOTS: u64 = 2 * METADATA;
/// The volume key's length: AES-256-XTS's two keys.
pub const KEY: usize = 64;
/// The anti-forensic split's stripes, as LUKS2 requires.
const STRIPES: usize = 4000;
/// The keyslot area's length: the split key, to the next 4 KiB.
const KEYSLOT_SIZE: u64 = ((KEY * STRIPES) as u64).div_ceil(4096) * 4096;
/// Where the data starts.
pub const DATA: u64 = KEYSLOTS + KEYSLOT_SIZE;
/// The data's sector size.
pub const SECTOR: u64 = 4096;
/// PBKDF2's iterations, for the keyslot and the digest: the fewest
/// cryptsetup takes.
const ITERATIONS: u32 = 1000;
/// The cipher, in the names cryptsetup and dm-crypt use.
const CIPHER: &str = "aes-xts-plain64";

const MAGIC: &[u8; 6] = b"LUKS\xba\xbe";
const MAGIC_SECOND: &[u8; 6] = b"SKUL\xba\xbe";

/// An opened LUKS2 partition: what dm-crypt needs to map it.
pub struct Volume {
    pub key: [u8; KEY],
    pub uuid: String,
}

impl Volume {
    /// The device-mapper `crypt` target for this volume on `device`, a
    /// partition of `size` bytes: its length in 512-byte sectors, and its
    /// parameters.
    pub fn target(&self, device: &str, size: u64) -> (u64, String) {
        let data = size.saturating_sub(DATA) / SECTOR * SECTOR;
        let key: String = self.key.iter().map(|b| format!("{b:02x}")).collect();
        (
            data / 512,
            format!(
                "{CIPHER} {key} 0 {device} {} 1 sector_size:{SECTOR}",
                DATA / 512
            ),
        )
    }
}

/// Whether `device` starts with a LUKS header.
pub fn is_formatted(device: &mut impl Read) -> bool {
    let mut magic = [0; 6];
    device.read_exact(&mut magic).is_ok() && &magic == MAGIC
}

/// Something kept in a LUKS2 header's tokens for whoever opens it, such
/// as the passphrase sealed by a TPM: its type, and its value, kept as
/// base64.
pub struct Token<'a> {
    pub kind: &'a str,
    pub value: &'a [u8],
}

/// Writes a new LUKS2 header and keyslot to `device`, holding a new random
/// volume key that `passphrase` opens, and `token` if there is one. What
/// was in the data area stays as it was, and reads as noise through the
/// new key.
pub fn format(
    device: &mut (impl Write + Seek),
    passphrase: &[u8],
    token: Option<&Token>,
) -> io::Result<Volume> {
    let key: [u8; KEY] = random()?;
    let uuid = uuid()?;

    // The keyslot: the split key, encrypted with a key from the passphrase.
    let kdf_salt: [u8; 32] = random()?;
    let slot_key = pbkdf2(passphrase, &kdf_salt, ITERATIONS, KEY)?;
    let mut split = split(&key)?;
    split.resize(KEYSLOT_SIZE as usize, 0);
    let area = xts(&slot_key, &split, true)?;

    // The digest, which says a key from a keyslot is the volume key.
    let digest_salt: [u8; 32] = random()?;
    let digest = pbkdf2(&key, &digest_salt, ITERATIONS, 32)?;

    let json = format!(
        concat!(
            r#"{{"keyslots":{{"0":{{"type":"luks2","key_size":{key},"#,
            r#""af":{{"type":"luks1","stripes":{stripes},"hash":"sha256"}},"#,
            r#""area":{{"type":"raw","offset":"{area_offset}","size":"{area_size}","encryption":"{cipher}","key_size":{key}}},"#,
            r#""kdf":{{"type":"pbkdf2","hash":"sha256","iterations":{iterations},"salt":"{kdf_salt}"}}}}}},"#,
            r#""tokens":{{{tokens}}},"#,
            r#""segments":{{"0":{{"type":"crypt","offset":"{data}","size":"dynamic","iv_tweak":"0","encryption":"{cipher}","sector_size":{sector}}}}},"#,
            r#""digests":{{"0":{{"type":"pbkdf2","keyslots":["0"],"segments":["0"],"hash":"sha256","iterations":{iterations},"salt":"{digest_salt}","digest":"{digest}"}}}},"#,
            r#""config":{{"json_size":"{json_size}","keyslots_size":"{area_size}"}}}}"#,
        ),
        key = KEY,
        stripes = STRIPES,
        area_offset = KEYSLOTS,
        area_size = KEYSLOT_SIZE,
        cipher = CIPHER,
        iterations = ITERATIONS,
        kdf_salt = base64(&kdf_salt),
        data = DATA,
        sector = SECTOR,
        digest_salt = base64(&digest_salt),
        digest = base64(&digest),
        json_size = METADATA - 4096,
        tokens = token.map_or(String::new(), |token| format!(
            r#""0":{{"type":"{}","keyslots":["0"],"value":"{}"}}"#,
            token.kind,
            base64(token.value)
        )),
    );

    for (offset, magic) in [(0, MAGIC), (METADATA, MAGIC_SECOND)] {
        let header = header(magic, offset, 1, &uuid, &json)?;
        device.seek(SeekFrom::Start(offset))?;
        device.write_all(&header)?;
    }
    device.seek(SeekFrom::Start(KEYSLOTS))?;
    device.write_all(&area)?;
    device.flush()?;
    Ok(Volume { key, uuid })
}

/// The value of the header's token of type `kind`, if it has one.
pub fn token(device: &mut (impl Read + Seek), kind: &str) -> io::Result<Option<Vec<u8>>> {
    token_with(device, kind, &kernel_sha256)
}

/// [`token`], checking the header's checksum with `sha256`: for a program
/// the kernel's crypto is closed to, which asks trustd.
pub fn token_with(
    device: &mut (impl Read + Seek),
    kind: &str,
    sha256: &dyn Fn(&[u8]) -> io::Result<[u8; 32]>,
) -> io::Result<Option<Vec<u8>>> {
    let (_, json) = [0, METADATA]
        .into_iter()
        .find_map(|offset| read_header(device, offset, sha256).ok())
        .ok_or_else(|| invalid("no LUKS2 header whose checksum holds"))?;
    let Some(token) = json.get(&["tokens", "0"]) else {
        return Ok(None);
    };
    match token.get(&["type"]) {
        Some(Value::String(found)) if found == kind => bytes(token, &["value"]).map(Some),
        _ => Ok(None),
    }
}

/// The values of every token of type `kind` in the header, in the order of
/// their IDs: more than one while a passphrase is sealed two ways, as
/// across a change of what it's sealed to.
pub fn tokens(device: &mut (impl Read + Seek), kind: &str) -> io::Result<Vec<Vec<u8>>> {
    let (_, json) = [0, METADATA]
        .into_iter()
        .find_map(|offset| read_header(device, offset, &kernel_sha256).ok())
        .ok_or_else(|| invalid("no LUKS2 header whose checksum holds"))?;
    let Some(Value::Object(tokens)) = json.get(&["tokens"]) else {
        return Ok(Vec::new());
    };
    let mut ids: Vec<(u64, &Value)> = tokens
        .iter()
        .filter_map(|(id, token)| Some((id.parse().ok()?, token)))
        .collect();
    ids.sort_by_key(|(id, _)| *id);
    ids.into_iter()
        .filter(|(_, token)| matches!(token.get(&["type"]), Some(Value::String(found)) if found == kind))
        .map(|(_, token)| bytes(token, &["value"]))
        .collect()
}

/// Makes the header's tokens `values`, each of type `kind` for keyslot 0,
/// in place of every token it had: both copies of the header written
/// again, the one at 0 last, each with the next sequence number, so a
/// write cut short leaves one whole copy. The keyslot and the data stay as
/// they are.
pub fn set_tokens(
    device: &mut (impl Read + Write + Seek),
    kind: &str,
    values: &[&[u8]],
) -> io::Result<()> {
    let (uuid, raw, seqid) = [0, METADATA]
        .into_iter()
        .find_map(|offset| raw_header(device, offset).ok())
        .ok_or_else(|| invalid("no LUKS2 header whose checksum holds"))?;
    let start = raw
        .find(r#""tokens":{"#)
        .ok_or_else(|| invalid("the header has no tokens"))?
        + r#""tokens":"#.len();
    let mut depth = 0;
    let mut end = None;
    for (i, byte) in raw.bytes().enumerate().skip(start) {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(i + 1);
                    break;
                }
            }
            _ => {}
        }
    }
    let end = end.ok_or_else(|| invalid("the header's tokens don't end"))?;
    let tokens: Vec<String> = values
        .iter()
        .enumerate()
        .map(|(id, value)| {
            format!(
                r#""{id}":{{"type":"{kind}","keyslots":["0"],"value":"{}"}}"#,
                base64(value)
            )
        })
        .collect();
    let json = format!("{}{{{}}}{}", &raw[..start], tokens.join(","), &raw[end..]);
    if json.len() > (METADATA - 4096) as usize {
        return Err(invalid("the tokens don't fit in the header"));
    }
    for (offset, magic) in [(METADATA, MAGIC_SECOND), (0, MAGIC)] {
        let header = header(magic, offset, seqid + 1, &uuid, &json)?;
        device.seek(SeekFrom::Start(offset))?;
        device.write_all(&header)?;
        device.flush()?;
    }
    Ok(())
}

/// The header copy at `offset`, if its checksum holds: its UUID, its JSON
/// as written, and its sequence number.
fn raw_header(device: &mut (impl Read + Seek), offset: u64) -> io::Result<(String, String, u64)> {
    let (uuid, _) = read_header(device, offset, &kernel_sha256)?;
    let mut header = vec![0u8; METADATA as usize];
    device.seek(SeekFrom::Start(offset))?;
    device.read_exact(&mut header)?;
    let seqid = u64::from_be_bytes(header[16..24].try_into().expect("8 bytes"));
    Ok((uuid, text(&header[4096..]), seqid))
}

/// Opens the LUKS2 partition on `device` with `passphrase`: reads its first
/// header whose checksum holds, decrypts its keyslot, and checks the key
/// against its digest.
pub fn open(device: &mut (impl Read + Seek), passphrase: &[u8]) -> io::Result<Volume> {
    let (uuid, json) = [0, METADATA]
        .into_iter()
        .find_map(|offset| read_header(device, offset, &kernel_sha256).ok())
        .ok_or_else(|| invalid("no LUKS2 header whose checksum holds"))?;
    let slot = json
        .get(&["keyslots", "0"])
        .ok_or_else(|| invalid("no keyslot 0"))?;
    let area_offset = number(slot, &["area", "offset"])?;
    let area_size = number(slot, &["area", "size"])?;
    let kdf_salt = bytes(slot, &["kdf", "salt"])?;
    let iterations = number(slot, &["kdf", "iterations"])? as u32;
    let digest = json
        .get(&["digests", "0"])
        .ok_or_else(|| invalid("no digest 0"))?;

    let mut area = vec![0; area_size as usize];
    device.seek(SeekFrom::Start(area_offset))?;
    device.read_exact(&mut area)?;
    let slot_key = pbkdf2(passphrase, &kdf_salt, iterations, KEY)?;
    let split = xts(&slot_key, &area[..KEY * STRIPES], false)?;
    let key = merge(&split)?;

    let expected = bytes(digest, &["digest"])?;
    let computed = pbkdf2(
        &key,
        &bytes(digest, &["salt"])?,
        number(digest, &["iterations"])? as u32,
        expected.len(),
    )?;
    if computed != expected {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the passphrase doesn't open the keyslot",
        ));
    }
    Ok(Volume {
        key: key
            .try_into()
            .map_err(|_| invalid("a volume key of the wrong length"))?,
        uuid,
    })
}

/// One copy of the header: the binary part, then the JSON, its checksum
/// over both.
fn header(magic: &[u8; 6], offset: u64, seqid: u64, uuid: &str, json: &str) -> io::Result<Vec<u8>> {
    let mut header = vec![0u8; METADATA as usize];
    header[..6].copy_from_slice(magic);
    header[6..8].copy_from_slice(&2u16.to_be_bytes());
    header[8..16].copy_from_slice(&METADATA.to_be_bytes());
    header[16..24].copy_from_slice(&seqid.to_be_bytes());
    header[72..78].copy_from_slice(b"sha256");
    let salt: [u8; 64] = random()?;
    header[104..168].copy_from_slice(&salt);
    header[168..168 + uuid.len()].copy_from_slice(uuid.as_bytes());
    header[256..264].copy_from_slice(&offset.to_be_bytes());
    header[4096..4096 + json.len()].copy_from_slice(json.as_bytes());
    let checksum = Hash::new("sha256", None)?.digest(&header)?;
    header[448..448 + checksum.len()].copy_from_slice(&checksum);
    Ok(header)
}

/// The header copy at `offset`, if its checksum holds: the UUID and the
/// JSON.
fn kernel_sha256(bytes: &[u8]) -> io::Result<[u8; 32]> {
    Hash::new("sha256", None)?
        .digest(bytes)?
        .try_into()
        .map_err(|_| invalid("SHA-256 gave the wrong length"))
}

fn read_header(
    device: &mut (impl Read + Seek),
    offset: u64,
    sha256: &dyn Fn(&[u8]) -> io::Result<[u8; 32]>,
) -> io::Result<(String, Value)> {
    let mut header = vec![0u8; METADATA as usize];
    device.seek(SeekFrom::Start(offset))?;
    device.read_exact(&mut header)?;
    if &header[..6] != MAGIC && &header[..6] != MAGIC_SECOND {
        return Err(invalid("not a LUKS header"));
    }
    let size = u64::from_be_bytes(header[8..16].try_into().expect("8 bytes"));
    if size != METADATA {
        return Err(invalid("a header of another size"));
    }
    let stored = header[448..480].to_vec();
    header[448..512].fill(0);
    let checksum = sha256(&header)?;
    if checksum[..] != stored[..] {
        return Err(invalid("the header's checksum doesn't hold"));
    }
    let uuid = text(&header[168..208]);
    let json = text(&header[4096..]);
    let value = json::parse(&json).ok_or_else(|| invalid("the header's JSON doesn't parse"))?;
    Ok((uuid, value))
}

/// The anti-forensic split of `key`: `STRIPES` blocks, all random but the
/// last, which is the key XORed with the others diffused together.
fn split(key: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(key.len() * STRIPES);
    let mut buffer = vec![0u8; key.len()];
    let mut stripe = vec![0u8; key.len()];
    for _ in 0..STRIPES - 1 {
        File::open("/dev/urandom")?.read_exact(&mut stripe)?;
        xor(&mut buffer, &stripe);
        buffer = diffuse(&buffer)?;
        out.extend_from_slice(&stripe);
    }
    xor(&mut buffer, key);
    out.extend_from_slice(&buffer);
    Ok(out)
}

/// The key from its split.
fn merge(split: &[u8]) -> io::Result<Vec<u8>> {
    let mut buffer = vec![0u8; KEY];
    let mut stripes = split.chunks(KEY);
    for stripe in stripes.by_ref().take(STRIPES - 1) {
        xor(&mut buffer, stripe);
        buffer = diffuse(&buffer)?;
    }
    let last = stripes.next().ok_or_else(|| invalid("a short keyslot"))?;
    xor(&mut buffer, last);
    Ok(buffer)
}

/// LUKS's diffusion: each 32-byte piece replaced by the SHA-256 of its
/// index and itself.
fn diffuse(block: &[u8]) -> io::Result<Vec<u8>> {
    let mut sha = Hash::new("sha256", None)?;
    let mut out = Vec::with_capacity(block.len());
    for (i, piece) in block.chunks(32).enumerate() {
        let mut input = (i as u32).to_be_bytes().to_vec();
        input.extend_from_slice(piece);
        let digest = sha.digest(&input)?;
        out.extend_from_slice(&digest[..piece.len()]);
    }
    Ok(out)
}

fn xor(into: &mut [u8], with: &[u8]) {
    into.iter_mut().zip(with).for_each(|(a, b)| *a ^= b);
}

/// PBKDF2 with HMAC-SHA-256 (RFC 8018).
fn pbkdf2(password: &[u8], salt: &[u8], iterations: u32, length: usize) -> io::Result<Vec<u8>> {
    let mut hmac = Hash::new("hmac(sha256)", Some(password))?;
    let mut out = Vec::with_capacity(length);
    for block in 1u32.. {
        if out.len() >= length {
            break;
        }
        let mut input = salt.to_vec();
        input.extend_from_slice(&block.to_be_bytes());
        let mut u = hmac.digest(&input)?;
        let mut t = u.clone();
        for _ in 1..iterations {
            u = hmac.digest(&u)?;
            xor(&mut t, &u);
        }
        out.extend_from_slice(&t);
    }
    out.truncate(length);
    Ok(out)
}

/// `data` through AES-XTS with `key`, in 512-byte sectors numbered from 0,
/// each sector's number its IV (`plain64`).
fn xts(key: &[u8], data: &[u8], encrypt: bool) -> io::Result<Vec<u8>> {
    let cipher = Cipher::new("xts(aes)", key)?;
    let mut out = Vec::with_capacity(data.len());
    for (sector, chunk) in data.chunks(512).enumerate() {
        let mut iv = [0u8; 16];
        iv[..8].copy_from_slice(&(sector as u64).to_le_bytes());
        let done = if encrypt {
            cipher.encrypt(&iv, chunk)?
        } else {
            cipher.decrypt(&iv, chunk)?
        };
        out.extend_from_slice(&done);
    }
    Ok(out)
}

fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// A random UUID, version 4.
fn uuid() -> io::Result<String> {
    let mut b: [u8; 16] = random()?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

/// A NUL-terminated string.
fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn number(value: &Value, path: &[&str]) -> io::Result<u64> {
    match value.get(path) {
        Some(Value::Number(n)) => Ok(*n),
        Some(Value::String(s)) => s.parse().map_err(|_| invalid("not a number")),
        _ => Err(invalid(&format!("no {}", path.join(".")))),
    }
}

fn bytes(value: &Value, path: &[&str]) -> io::Result<Vec<u8>> {
    match value.get(path) {
        Some(Value::String(s)) => unbase64(s).ok_or_else(|| invalid("not base64")),
        _ => Err(invalid(&format!("no {}", path.join(".")))),
    }
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(BASE64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut n, mut bits) = (0u32, 0);
    for c in text.bytes().filter(|&c| c != b'=') {
        n = n << 6 | BASE64.iter().position(|&b| b == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
        }
    }
    Some(out)
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

#[cfg(test)]
mod tests;
