// SPDX-License-Identifier: MPL-2.0

//! Asking a name server: whether one answers, by one DNS query for a name
//! under `.invalid`, which no server holds (RFC 6761), so any working
//! server answers it at once, that the name doesn't exist, without asking
//! anyone else (a dead or refusing server doesn't); and what one says a
//! name's addresses are, for a live check.

use std::net::Ipv4Addr;

/// The name asked for.
pub const NAME: &str = "resolvable.invalid";

/// A query, with `id`, for [`NAME`]'s IPv4 address, recursion desired.
pub fn query(id: u16) -> Vec<u8> {
    query_for(NAME, id).unwrap_or_default()
}

/// A query, with `id`, for `name`'s IPv4 addresses, recursion desired, or
/// why `name` can't be asked for.
pub fn query_for(name: &str, id: u16) -> Result<Vec<u8>, String> {
    let name = name.strip_suffix('.').unwrap_or(name);
    if name.is_empty() || name.len() > 253 {
        return Err(format!("{name:?} isn't a name"));
    }
    let mut message = Vec::with_capacity(18 + name.len());
    message.extend_from_slice(&id.to_be_bytes());
    // Recursion desired; one question.
    message.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in name.split('.') {
        if label.is_empty() || label.len() > 63 || !label.is_ascii() {
            return Err(format!("{name:?} isn't a name"));
        }
        message.push(label.len() as u8);
        message.extend_from_slice(label.as_bytes());
    }
    // The root, type A, class IN.
    message.extend_from_slice(&[0, 0, 1, 0, 1]);
    Ok(message)
}

/// What a name server said of a name it was asked for.
#[derive(Debug, PartialEq, Eq)]
pub enum Said {
    /// Its IPv4 addresses, following any aliases.
    Addresses(Vec<Ipv4Addr>),
    /// That it exists, with no IPv4 address.
    NoAddress,
    /// That there's no such name.
    NoSuchName,
    /// That it couldn't answer: its response code, in words.
    Failed(&'static str),
}

/// What `reply` says, if it is a response to query `id`.
pub fn said(reply: &[u8], id: u16) -> Option<Said> {
    let [high, low, flags, codes, ..] = *reply else {
        return None;
    };
    if u16::from_be_bytes([high, low]) != id || flags & 0x80 == 0 {
        return None;
    }
    Some(match codes & 0x0f {
        0 => {
            let Ok(message) = mdns::Message::parse(reply) else {
                return Some(Said::Failed("a response that can't be read"));
            };
            let addresses: Vec<Ipv4Addr> = message
                .answers
                .iter()
                .filter_map(|record| match record.data {
                    mdns::Data::A(address) => Some(address),
                    _ => None,
                })
                .collect();
            if addresses.is_empty() {
                Said::NoAddress
            } else {
                Said::Addresses(addresses)
            }
        }
        3 => Said::NoSuchName,
        1 => Said::Failed("a format error"),
        2 => Said::Failed("a server failure"),
        4 => Said::Failed("not implemented"),
        5 => Said::Failed("refused"),
        _ => Said::Failed("an error"),
    })
}

/// Whether `reply` answers query `id`: a response with that ID that says
/// the name was found or doesn't exist. A server failure or refusal is a
/// server that can't resolve.
pub fn answers(reply: &[u8], id: u16) -> bool {
    let [high, low, flags, codes, ..] = *reply else {
        return false;
    };
    let response = flags & 0x80 != 0;
    let rcode = codes & 0x0f;
    u16::from_be_bytes([high, low]) == id && response && (rcode == 0 || rcode == 3)
}

/// The name a query asks about: its first question's, lowercase, if it is
/// a query with one.
pub fn question(query: &[u8]) -> Option<String> {
    let [_, _, flags, _, _, count, ..] = *query else {
        return None;
    };
    if flags & 0x80 != 0 || count == 0 {
        return None;
    }
    let mut labels = Vec::new();
    let mut at = 12;
    loop {
        let len = usize::from(*query.get(at)?);
        if len == 0 {
            break;
        }
        // A question's name is never compressed.
        if len > 63 {
            return None;
        }
        let label = query.get(at + 1..at + 1 + len)?;
        labels.push(String::from_utf8_lossy(label).to_ascii_lowercase());
        at += 1 + len;
    }
    (!labels.is_empty()).then(|| labels.join("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_names_what_it_asks_about() {
        let query = query_for("Time.Cloudflare.com", 7).unwrap();
        assert_eq!(question(&query).as_deref(), Some("time.cloudflare.com"));
        // A reply is no question; nor is a message cut short.
        let mut reply = query.clone();
        reply[2] |= 0x80;
        assert_eq!(question(&reply), None);
        assert_eq!(question(&query[..14]), None);
    }

    #[test]
    fn a_query_asks_for_the_invalid_name() {
        let message = query(0x1234);
        assert_eq!(&message[..4], &[0x12, 0x34, 0x01, 0x00]);
        assert_eq!(
            &message[12..],
            b"\x0aresolvable\x07invalid\x00\x00\x01\x00\x01"
        );
    }

    #[test]
    fn only_a_reply_that_resolved_answers() {
        // No such name: it resolved.
        assert!(answers(&[0x12, 0x34, 0x81, 0x83, 0, 1], 0x1234));
        assert!(answers(&[0x12, 0x34, 0x81, 0x80, 0, 1], 0x1234));
        // Another query's, a query, a server failure, a refusal.
        assert!(!answers(&[0x43, 0x21, 0x81, 0x83], 0x1234));
        assert!(!answers(&[0x12, 0x34, 0x01, 0x00], 0x1234));
        assert!(!answers(&[0x12, 0x34, 0x81, 0x82], 0x1234));
        assert!(!answers(&[0x12, 0x34, 0x81, 0x85], 0x1234));
        assert!(!answers(&[0x12], 0x1234));
    }

    #[test]
    fn a_query_for_a_name_asks_for_its_address() {
        let message = query_for("example.com.", 7).unwrap();
        assert_eq!(&message[12..], b"\x07example\x03com\x00\x00\x01\x00\x01");
        assert!(query_for("", 7).is_err());
        assert!(query_for("a..b", 7).is_err());
        assert!(query_for(&"a".repeat(64), 7).is_err());
    }

    #[test]
    fn a_reply_says_the_addresses_or_why_none() {
        // example.com, an alias to www.example.com, which is 192.0.2.7.
        let mut reply = vec![0, 7, 0x81, 0x80, 0, 1, 0, 2, 0, 0, 0, 0];
        reply.extend_from_slice(b"\x07example\x03com\x00\x00\x01\x00\x01");
        reply.extend_from_slice(b"\xc0\x0c\x00\x05\x00\x01\x00\x00\x00\x3c\x00\x06\x03www\xc0\x0c");
        reply
            .extend_from_slice(b"\xc0\x29\x00\x01\x00\x01\x00\x00\x00\x3c\x00\x04\xc0\x00\x02\x07");
        assert_eq!(
            said(&reply, 7),
            Some(Said::Addresses(vec![Ipv4Addr::new(192, 0, 2, 7)]))
        );
        assert_eq!(said(&reply, 8), None);
        assert_eq!(said(&[0, 7, 0x81, 0x83, 0, 0], 7), Some(Said::NoSuchName));
        assert_eq!(
            said(&[0, 7, 0x81, 0x85, 0, 0], 7),
            Some(Said::Failed("refused"))
        );
        assert_eq!(said(&[0, 7, 0x01, 0x00, 0, 0], 7), None);
    }
}
