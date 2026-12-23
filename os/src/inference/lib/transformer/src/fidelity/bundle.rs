// SPDX-License-Identifier: MPL-2.0

//! OQV1 identifies the reference build, fixed suite and ordered GGUF files.
//! A signed request pins the digest of the entire artifact separately.

use super::{PROMPTS, REFERENCE, Result};

pub const LIMIT: usize = 512 * 1024 * 1024;

fn identity(parts: &[&str]) -> Result<Vec<u8>> {
    if parts.is_empty() || parts.len() > 256 {
        return Err("invalid model part count".into());
    }
    let mut out = b"OQV1".to_vec();
    out.extend(REFERENCE.as_bytes());
    out.extend((parts.len() as u32).to_le_bytes());
    for part in parts {
        if part.len() != 64 || !part.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err("invalid model digest".into());
        }
        out.extend(part.as_bytes());
    }
    Ok(out)
}

/// Generate in memory so a failed reference never publishes a partial suite.
pub fn encode(parts: &[&str], mut frame: impl FnMut(&str) -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    let mut out = identity(parts)?;
    for prompt in PROMPTS {
        let bytes = frame(prompt)?;
        if bytes.is_empty() || bytes.len() > LIMIT.saturating_sub(out.len() + 4) {
            return Err("empty or oversize reference frame".into());
        }
        out.extend((bytes.len() as u32).to_le_bytes());
        out.extend(bytes);
    }
    Ok(out)
}

/// Inspect all frame boundaries before replay. Validate OFR1 contents against
/// the loaded tokenizer and architecture with parse before using each frame.
pub fn decode<'a>(bytes: &'a [u8], parts: &[&str]) -> Result<[&'a [u8]; PROMPTS.len()]> {
    if bytes.len() > LIMIT {
        return Err("oversize reference".into());
    }
    let mut rest = bytes
        .strip_prefix(identity(parts)?.as_slice())
        .ok_or("wrong trace version, reference build or ordered model digests")?;
    let mut frames = [&[][..]; PROMPTS.len()];
    for frame in &mut frames {
        let size = rest
            .split_first_chunk::<4>()
            .ok_or("missing reference frame")?;
        let len = u32::from_le_bytes(*size.0) as usize;
        if len == 0 {
            return Err("empty reference frame".into());
        }
        rest = size.1;
        *frame = rest.split_off(..len).ok_or("truncated reference frame")?;
    }
    if !rest.is_empty() {
        return Err("trailing reference bytes".into());
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_exact_build_order_and_complete_suite() -> Result {
        let first = "a".repeat(64);
        let second = "b".repeat(64);
        let pins = [first.as_str(), second.as_str()];
        let mut bytes = encode(&pins, |prompt| Ok(prompt.as_bytes().to_vec()))?;
        assert_eq!(decode(&bytes, &pins)?, PROMPTS.map(str::as_bytes));
        assert!(decode(&bytes, &[&second, &first]).is_err());
        assert!(decode(&bytes, &[&first]).is_err());
        assert!(encode(&[], |_| unreachable!()).is_err());
        for n in 0..bytes.len() {
            assert!(decode(&bytes[..n], &pins).is_err());
        }
        for i in [0, 4, 4 + REFERENCE.len(), identity(&pins)?.len() + 3] {
            bytes[i] ^= 128;
            assert!(decode(&bytes, &pins).is_err());
            bytes[i] ^= 128;
        }
        bytes.push(0);
        assert!(decode(&bytes, &pins).is_err());
        Ok(())
    }
}
