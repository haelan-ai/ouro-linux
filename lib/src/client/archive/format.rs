// SPDX-License-Identifier: MPL-2.0

use super::{Archive, Entry, ScopedAddress, invalid};
use crate::ring::authority::inventory::digest;
use std::collections::BTreeMap;
use std::io;

const VERSION: &[u8] = b"OURO-ARCHIVE\x01";
pub(super) const MAX_BYTES: usize = 32 << 20;
const MAX_ROWS: usize = 65536;
const MAX_FIELDS: usize = 262144;
const MAX_NAME: usize = 4096;

// All lengths on disk are big-endian u32 byte counts. Bound the decoded
// allocation separately, including very short names and empty values.
pub(super) fn check(source: &str, rows: &[Entry]) -> io::Result<()> {
    if rows.len() > MAX_ROWS || source.is_empty() || source.len() > MAX_NAME {
        return Err(invalid());
    }
    let mut bytes = VERSION.len() + 32 + 4 + source.len() + 4;
    let mut fields = 0;
    for row in rows {
        let key = &row.key;
        fields += row.fields.len();
        if fields > MAX_FIELDS || row.fields.is_empty() {
            return Err(invalid());
        }
        bytes += 4;
        for s in [key.namespace(), &key.r#type, &key.id]
            .into_iter()
            .chain(row.fields.keys().map(String::as_str))
        {
            if s.len() > MAX_NAME {
                return Err(invalid());
            }
            bytes += 4 + s.len();
        }
        for value in row.fields.values() {
            if value.len() > MAX_BYTES {
                return Err(invalid());
            }
            bytes += 4 + value.len();
            if bytes > MAX_BYTES {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

fn put(out: &mut Vec<u8>, s: &str) {
    out.extend((s.len() as u32).to_be_bytes());
    out.extend(s.as_bytes());
}

fn number(input: &mut &[u8]) -> io::Result<usize> {
    Ok(u32::from_be_bytes(
        input
            .split_off(..4)
            .ok_or_else(invalid)?
            .try_into()
            .map_err(|_| invalid())?,
    ) as usize)
}

fn take(input: &mut &[u8], max: usize) -> io::Result<String> {
    let n = number(input)?;
    if n > max {
        return Err(invalid());
    }
    let bytes = input.split_off(..n).ok_or_else(invalid)?;
    Ok(std::str::from_utf8(bytes)
        .map_err(|_| invalid())?
        .to_owned())
}

impl Archive {
    /// Encode a complete, deterministic snapshot. The checksum detects
    /// corruption. Authentication and access to these bytes belong to the host.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = VERSION.to_vec();
        put(&mut out, &self.source);
        out.extend((self.rows.len() as u32).to_be_bytes());
        for row in &self.rows {
            put(&mut out, row.key.namespace());
            put(&mut out, &row.key.r#type);
            put(&mut out, &row.key.id);
            out.extend((row.fields.len() as u32).to_be_bytes());
            for (name, value) in &row.fields {
                put(&mut out, name);
                put(&mut out, value);
            }
        }
        out.extend(digest(&out));
        out
    }

    /// Open only a complete snapshot of the expected source. No partial
    /// results are available on failure, even for an intact prefix.
    pub fn decode(expected: &str, bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() > MAX_BYTES || bytes.len() < VERSION.len() + 32 {
            return Err(invalid());
        }
        let (body, hash) = bytes.split_at(bytes.len() - 32);
        let mut input = body.strip_prefix(VERSION).ok_or_else(invalid)?;
        if hash != digest(body) || take(&mut input, MAX_NAME)? != expected {
            return Err(invalid());
        }
        let count = number(&mut input)?;
        if count > MAX_ROWS {
            return Err(invalid());
        }
        let mut left = MAX_FIELDS;
        let mut rows = Vec::new();
        for _ in 0..count {
            let key = ScopedAddress::new(
                &take(&mut input, MAX_NAME)?,
                &take(&mut input, MAX_NAME)?,
                &take(&mut input, MAX_NAME)?,
            );
            let n = number(&mut input)?;
            left = left.checked_sub(n).ok_or_else(invalid)?;
            let mut fields = BTreeMap::new();
            for _ in 0..n {
                let name = take(&mut input, MAX_NAME)?;
                if fields
                    .last_key_value()
                    .is_some_and(|(last, _)| last >= &name)
                {
                    return Err(invalid());
                }
                fields.insert(name, take(&mut input, MAX_BYTES)?);
            }
            rows.push(Entry { key, fields });
        }
        if !input.is_empty() {
            return Err(invalid());
        }
        Self::new(expected, rows)
    }
}
