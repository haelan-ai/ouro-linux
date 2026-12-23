// SPDX-License-Identifier: MPL-2.0

//! The config's saved copy: how it is laid out on the node's state
//! partition, so it survives a reboot. No filesystem: the partition's first
//! two MiB hold two slots of one MiB each, each a header and the config in
//! force as one multi-document text; the history follows them.
//!
//! ```text
//! magic       8 bytes   "NODECONF"
//! generation  8 bytes   little-endian; the newest valid slot wins
//! length      4 bytes   little-endian; the text's length
//! checksum    4 bytes   CRC-32 of generation, length and text
//! text        length bytes
//! ```
//!
//! A save goes to the older slot, with the next generation, so a crash
//! halfway through one leaves the other whole. Reading on a blank or
//! damaged slot finds nothing in it.

pub mod installation;

/// What starts a slot.
const MAGIC: &[u8; 8] = b"NODECONF";

/// The header's length.
pub const HEADER: usize = 24;

/// One slot's content: its generation and the config text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub generation: u64,
    pub text: String,
}

/// `text` as slot bytes, with `generation`.
pub fn encode(generation: u64, text: &str) -> Vec<u8> {
    let length = u32::try_from(text.len()).expect("config under 4 GiB");
    let mut out = Vec::with_capacity(HEADER + text.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&generation.to_le_bytes());
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(&checksum(generation, length, text.as_bytes()).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
    out
}

/// The text length a header gives, so a reader knows how much more to
/// read; `None` if `header` doesn't start a slot.
pub fn length(header: &[u8]) -> Option<usize> {
    if header.len() < HEADER || &header[..8] != MAGIC {
        return None;
    }
    Some(u32::from_le_bytes(header[16..20].try_into().ok()?) as usize)
}

/// The slot in `bytes`, header and text, if it's whole.
pub fn decode(bytes: &[u8]) -> Option<Slot> {
    let length = length(bytes)?;
    let generation = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let sum = u32::from_le_bytes(bytes[20..24].try_into().ok()?);
    let text = bytes.get(HEADER..HEADER + length)?;
    if checksum(generation, length as u32, text) != sum {
        return None;
    }
    Some(Slot {
        generation,
        text: String::from_utf8(text.to_vec()).ok()?,
    })
}

/// Of the two slots, the newest whole one, and which, 0 or 1.
pub fn newest(slots: [Option<Slot>; 2]) -> Option<(usize, Slot)> {
    let [first, second] = slots;
    match (first, second) {
        (Some(a), Some(b)) if b.generation > a.generation => Some((1, b)),
        (Some(a), _) => Some((0, a)),
        (None, Some(b)) => Some((1, b)),
        (None, None) => None,
    }
}

fn checksum(generation: u64, length: u32, text: &[u8]) -> u32 {
    let mut crc = !0u32;
    let bytes = generation
        .to_le_bytes()
        .into_iter()
        .chain(length.to_le_bytes())
        .chain(text.iter().copied());
    for byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::{Slot, decode, encode, newest};

    #[test]
    fn a_slot_reads_back_as_written() {
        let bytes = encode(7, "api:\n  namespace: network\n");
        let slot = decode(&bytes).unwrap();
        assert_eq!(slot.generation, 7);
        assert_eq!(slot.text, "api:\n  namespace: network\n");
    }

    #[test]
    fn a_damaged_or_blank_slot_is_nothing() {
        let mut bytes = encode(7, "hostname: node1\n");
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        assert_eq!(decode(&bytes), None);
        assert_eq!(decode(&[0; 64]), None);
        // Cut short, as by a crash halfway through a write.
        let whole = encode(7, "hostname: node1\n");
        assert_eq!(decode(&whole[..whole.len() - 3]), None);
    }

    #[test]
    fn the_newest_whole_slot_wins() {
        let slot = |generation| {
            Some(Slot {
                generation,
                text: String::new(),
            })
        };
        assert_eq!(
            newest([slot(3), slot(4)]).map(|(at, s)| (at, s.generation)),
            Some((1, 4))
        );
        assert_eq!(newest([slot(5), slot(4)]).map(|(at, _)| at), Some(0));
        assert_eq!(newest([None, slot(1)]).map(|(at, _)| at), Some(1));
        assert_eq!(newest([None, None]), None);
    }
}

/// One apply kept for the next boot: the documents as applied, exactly,
/// with the signature over them and its signer's certificate, if signed,
/// and for an edit that emptied a namespace, the namespace. At boot each is
/// applied again, signature and all, so a signing node checks it again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Apply {
    pub documents: String,
    pub namespace: Option<String>,
    /// Its parent's hash (`store::parent`), which its signature covers.
    pub parent: Option<String>,
    pub signature: Option<Vec<u8>>,
    pub certificate: Option<String>,
    /// An envelope's header, when the apply was one: what the signature
    /// is over, naming `documents`, its content, by SHA-256. Its head, as
    /// the node holds it, comes back with it at boot.
    pub envelope: Option<String>,
}

impl Apply {
    /// The namespaces it sets: those of its documents, and the one it
    /// emptied.
    pub fn namespaces(&self) -> std::collections::BTreeSet<String> {
        let mut out: std::collections::BTreeSet<String> = crate::parse(&self.documents)
            .unwrap_or_default()
            .into_iter()
            .map(|document| document.namespace)
            .collect();
        out.extend(self.namespace.clone());
        out
    }

    /// The apply an `APPLIED` record describes, if it set config: none for
    /// an intent.
    pub fn from_applied(text: &str) -> Option<Self> {
        let read = store::Read::of(text.as_bytes());
        let field = |key: &str| read.get(key).map(str::to_owned);
        if field("intent").is_some() {
            return None;
        }
        let documents = field("applied")?;
        Some(Self {
            documents: documents
                .strip_suffix('\n')
                .unwrap_or(&documents)
                .to_owned(),
            namespace: field("namespace"),
            parent: field("parent"),
            signature: field("signature").and_then(|hex| unhex(&hex)),
            certificate: field("certificate").map(|text| text.trim_end().to_owned() + "\n"),
            envelope: field("envelope"),
        })
    }
}

/// Keeps `new` with `kept`, dropping what's replaced, so applying what's
/// left again, in order, gives the same config. An apply changes only its
/// documents, so an older one goes once later ones have set or deleted
/// each document it set; one that deleted a document, once a later one
/// touched it or no older one kept sets it again; and one that emptied a
/// namespace, once a later one emptied it too or no older one kept sets
/// anything there.
pub fn supersede(kept: &mut Vec<Apply>, new: Apply) {
    kept.push(new);
    loop {
        let touched: Vec<Touched> = kept.iter().map(Touched::of).collect();
        let gone = (0..kept.len().saturating_sub(1)).rev().find(|&at| {
            let later = &touched[at + 1..];
            let older = &touched[..at];
            let covered = |namespace: &str, id: &str| {
                later
                    .iter()
                    .any(|t| t.emptied.as_deref() == Some(namespace) || t.covers(id))
            };
            let mine = &touched[at];
            // An envelope's apply holds its head: only a newer serial of the
            // same envelope replaces it, never a local apply that happens to
            // set the same documents.
            if let Some(name) = &mine.envelope {
                return later.iter().any(|t| t.envelope.as_ref() == Some(name));
            }
            mine.set
                .iter()
                .all(|(namespace, id)| covered(namespace, id))
                && mine.deleted.iter().all(|(namespace, id)| {
                    covered(namespace, id)
                        || !older.iter().any(|t| t.set.iter().any(|s| s.1 == *id))
                })
                && mine.emptied.as_deref().is_none_or(|namespace| {
                    later
                        .iter()
                        .any(|t| t.emptied.as_deref() == Some(namespace))
                        || !older.iter().any(|t| t.set.iter().any(|s| s.0 == namespace))
                })
        });
        match gone {
            Some(at) => {
                kept.remove(at);
            }
            None => break,
        }
    }
}

/// What one kept apply touches: the documents it sets and deletes, by
/// namespace and ID, and the namespace it emptied.
struct Touched {
    /// The envelope it was, by name.
    envelope: Option<String>,
    set: Vec<(String, String)>,
    deleted: Vec<(String, String)>,
    emptied: Option<String>,
    /// The documents it sets that keep a sensitive value by the mask
    /// (`schema::MASK`): they don't replace the apply that set the value,
    /// which the replay needs first.
    keeping: Vec<String>,
}

impl Touched {
    fn of(apply: &Apply) -> Self {
        let documents = crate::parse(&apply.documents).unwrap_or_default();
        let (deleted, set): (Vec<_>, Vec<_>) = documents.into_iter().partition(|d| d.delete);
        let keeping = set
            .iter()
            .filter(|d| crate::yaml::render(&d.spec).contains(crate::schema::MASK))
            .map(crate::Document::id)
            .collect();
        let ids = |documents: Vec<crate::Document>| {
            documents
                .into_iter()
                .map(|d| (d.namespace.clone(), d.id()))
                .collect()
        };
        Self {
            envelope: apply
                .envelope
                .as_deref()
                .and_then(|header| envelope::Header::parse(header).ok())
                .map(|header| header.name),
            emptied: apply
                .namespace
                .clone()
                .filter(|_| set.is_empty() && deleted.is_empty()),
            set: ids(set),
            deleted: ids(deleted),
            keeping,
        }
    }

    /// Whether this apply sets or deletes `id` whole, replacing what an
    /// older one did to it.
    fn covers(&self, id: &str) -> bool {
        self.set
            .iter()
            .chain(&self.deleted)
            .any(|(_, i)| i == id && !self.keeping.iter().any(|k| k == id))
    }
}

/// `applies` as a slot's text: a YAML stream, one document an apply, each
/// a map of `namespace`, `parent`, `signature` (hex), `certificate`,
/// `envelope` and `documents`, the text as applied, byte for byte; a key
/// with nothing to say is left out.
pub fn encode_applies(applies: &[Apply]) -> String {
    let text = |text: &str| yaml::Value::Scalar(text.to_owned());
    let mut out = String::new();
    for apply in applies {
        let mut fields = Vec::new();
        if let Some(namespace) = &apply.namespace {
            fields.push(("namespace".to_owned(), text(namespace)));
        }
        if let Some(parent) = &apply.parent {
            fields.push(("parent".to_owned(), text(parent)));
        }
        if let Some(signature) = &apply.signature {
            let hex: String = signature.iter().map(|b| format!("{b:02x}")).collect();
            fields.push(("signature".to_owned(), text(&hex)));
        }
        if let Some(certificate) = &apply.certificate {
            fields.push((
                "certificate".to_owned(),
                text(&format!("{}\n", certificate.trim_end())),
            ));
        }
        if let Some(envelope) = &apply.envelope {
            fields.push(("envelope".to_owned(), text(envelope)));
        }
        fields.push(("documents".to_owned(), text(&apply.documents)));
        out.push_str("---\n");
        out.push_str(&yaml::render(&yaml::Value::Map(fields)));
    }
    out
}

/// The applies a slot's text keeps, or why it can't be read: each document
/// of its stream an apply, in order. A key this release doesn't know is
/// passed over, since a release that falls back reads what a newer one
/// saved; a slot that isn't YAML is refused.
pub fn decode_applies(text: &str) -> Result<Vec<Apply>, String> {
    let not = |why: String| format!("the saved config is not YAML: {why}");
    yaml::parse(text)
        .map_err(not)?
        .into_iter()
        .enumerate()
        .map(|(at, (_, value))| {
            let yaml::Value::Map(_) = &value else {
                return Err(not(format!("apply {} isn't a map", at + 1)));
            };
            let field = |key: &str| {
                value
                    .get(key)
                    .and_then(yaml::Value::as_str)
                    .map(str::to_owned)
            };
            Ok(Apply {
                // No documents, as an apply that emptied a namespace has,
                // is an unset field: empty text.
                documents: field("documents").unwrap_or_default(),
                namespace: field("namespace"),
                parent: field("parent"),
                signature: match field("signature") {
                    Some(hex) => Some(unhex(&hex).ok_or_else(|| {
                        format!(
                            "the saved config's apply {}: its signature isn't hex",
                            at + 1
                        )
                    })?),
                    None => None,
                },
                certificate: field("certificate"),
                envelope: field("envelope"),
            })
        })
        .collect()
}

fn unhex(hex: &str) -> Option<Vec<u8>> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod applies {
    use super::*;

    const LINK: &str = "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: eth0\n  up: true\n";
    const SYNC: &str = "api:\n  namespace: time\n  kind: Sync\n  version: v1\n  facet: configuration\nspec:\n  servers:\n  - a\n";

    fn apply(documents: &str, signed: bool) -> Apply {
        Apply {
            documents: documents.to_owned(),
            namespace: None,
            parent: signed.then(|| "ab".repeat(32)),
            signature: signed.then(|| vec![1, 2, 255]),
            certificate: signed
                .then(|| "-----BEGIN CERTIFICATE-----\nx\n-----END CERTIFICATE-----\n".to_owned()),
            envelope: None,
        }
    }

    #[test]
    fn kept_applies_read_back_the_same() {
        let kept = vec![apply(LINK, true), apply(SYNC, false)];
        assert_eq!(decode_applies(&encode_applies(&kept)), Ok(kept));
        assert_eq!(decode_applies(""), Ok(Vec::new()));
    }

    /// What was applied comes back byte for byte, whatever it holds, so its
    /// signature still holds at boot.
    #[test]
    fn applied_text_reads_back_byte_for_byte() {
        let texts = [
            "",
            "name: eth0   \nup: true  ",
            "api:\n  kind: Link",
            "api:\n  kind: Link\n\n\n",
            "a: 1\n---\nb: 2\n",
            "a: 1\n...\nb: 2\n",
            "a:\tb\n\tc\n",
            "a: 1\r\nb: 2\r\n",
            "name: café ✓ 名前\n",
            "\nname: eth0\n",
            " lead: x\n-dash\n# hash\n",
            "=== apply\nnamespace=x\n",
        ];
        for text in texts {
            let kept = vec![apply(text, true), apply(text, false)];
            let back = decode_applies(&encode_applies(&kept)).unwrap();
            // What the signature is over is the same text.
            for (was, read) in kept.iter().zip(&back) {
                assert_eq!(
                    store::signed(
                        read.parent.as_deref(),
                        read.namespace.as_deref(),
                        &read.documents
                    ),
                    store::signed(
                        was.parent.as_deref(),
                        was.namespace.as_deref(),
                        &was.documents
                    ),
                );
            }
            assert_eq!(back, kept, "{text:?}");
        }
        // An envelope's header, and a namespace emptied, come back too.
        let mut emptied = apply("", true);
        emptied.namespace = Some("time".to_owned());
        emptied.envelope = Some("name: e\n---\nx\n".to_owned());
        assert_eq!(
            decode_applies(&encode_applies(std::slice::from_ref(&emptied))),
            Ok(vec![emptied])
        );
    }

    /// A slot in the form before YAML is refused, saying so; a key this
    /// release doesn't know is passed over, since a release that falls back
    /// reads what a newer one saved.
    #[test]
    fn a_slot_not_in_yaml_is_refused_and_an_unknown_key_passed_over() {
        let old = "=== apply\nparent=abab\nsignature=0102ff\n=== documents\napi:\n  kind: Link\n";
        let refused = decode_applies(old).unwrap_err();
        assert!(refused.contains("not YAML"), "{refused}");
        let newer = format!("{}later: x\n", encode_applies(&[apply(LINK, true)]));
        assert_eq!(decode_applies(&newer), Ok(vec![apply(LINK, true)]));
    }

    #[test]
    fn an_apply_replaces_the_ones_it_covers() {
        let mut kept = vec![apply(LINK, true), apply(SYNC, true)];
        supersede(&mut kept, apply(LINK, false));
        assert_eq!(kept, vec![apply(SYNC, true), apply(LINK, false)]);
    }

    #[test]
    fn applies_of_one_namespace_each_replace_one_of_two() {
        let both = apply(&format!("{LINK}---\n{SYNC}"), false);
        let mut kept = vec![both.clone()];
        supersede(&mut kept, apply(LINK, true));
        assert_eq!(kept, vec![both, apply(LINK, true)]);
        supersede(&mut kept, apply(SYNC, true));
        assert_eq!(kept, vec![apply(LINK, true), apply(SYNC, true)]);
    }

    #[test]
    fn an_apply_keeps_the_documents_it_leaves_out() {
        const LO: &str = "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: lo\n  up: true\n";
        const NO_LO: &str = "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\ndelete: true\nspec:\n  name: lo\n";
        // Another document of the same namespace leaves the first in.
        let mut kept = vec![apply(LINK, true)];
        supersede(&mut kept, apply(LO, true));
        assert_eq!(kept, vec![apply(LINK, true), apply(LO, true)]);
        // Deleting it covers the apply that set it, and stays while an
        // older apply still sets what it deleted.
        supersede(&mut kept, apply(NO_LO, true));
        assert_eq!(kept, vec![apply(LINK, true), apply(NO_LO, true)]);
        // Once nothing older sets it, the deletion goes too.
        let mut kept = vec![apply(NO_LO, true)];
        supersede(&mut kept, apply(SYNC, true));
        assert_eq!(kept, vec![apply(SYNC, true)]);
    }

    #[test]
    fn an_applied_record_gives_its_apply_and_an_intent_none() {
        let text = |text: &str| crate::yaml::Value::Scalar(text.to_owned());
        let record = crate::yaml::render(&crate::yaml::Value::Map(vec![
            ("requester".to_owned(), text("admin")),
            ("time".to_owned(), text("1")),
            ("signer".to_owned(), text("admin")),
            ("parent".to_owned(), text(&"ab".repeat(32))),
            ("signature".to_owned(), text("0102ff")),
            (
                "certificate".to_owned(),
                text("-----BEGIN CERTIFICATE-----\nx\n-----END CERTIFICATE-----\n"),
            ),
            ("applied".to_owned(), text(&format!("{LINK}\n"))),
            ("config".to_owned(), text(LINK)),
        ]));
        assert_eq!(Apply::from_applied(&record), Some(apply(LINK, true)));
        assert_eq!(
            Apply::from_applied("requester: admin\nintent: node.Reboot.v1.action/1.1\n"),
            None
        );
    }
}
