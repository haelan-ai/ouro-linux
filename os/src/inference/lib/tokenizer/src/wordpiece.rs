// SPDX-License-Identifier: MPL-2.0

//! BERT single sequences. The model carries its Unicode preprocessing
//! table, so the node does not inherit a host locale or Unicode version.

use super::{Error, Header, Value, split_special};
use std::collections::HashMap;

pub struct WordPiece {
    pieces: HashMap<String, u32>,
    special: Vec<(String, u32)>,
    start: u32,
    end: u32,
    unknown: u32,
    context: usize,
    rules: Vec<Rule>,
}

/// The sorted, disjoint ranges change a character, isolate it as a word,
/// or (for an empty replacement) delete it. Unlisted characters pass through.
struct Rule {
    first: u32,
    last: u32,
    replacement: Option<String>,
}

impl Rule {
    fn read(row: &str) -> Option<Self> {
        let mut fields = row.splitn(3, ':');
        let first = fields.next()?.parse().ok()?;
        let last = fields.next()?.parse().ok()?;
        if first > last || last > char::MAX as u32 {
            return None;
        }
        let replacement = match fields.next()? {
            "+" => None,
            s if s.len() <= 32 => Some(s.strip_prefix('=')?.into()),
            _ => return None,
        };
        Some(Self {
            first,
            last,
            replacement,
        })
    }
}

impl WordPiece {
    pub fn new(header: &Header) -> Result<Self, Error> {
        let get = |name| header.get(name).ok_or(Error::Missing(name));
        if get("tokenizer.ggml.model")?.as_str() != Some("bert")
            || get("tokenizer.ggml.pre")?.as_str() != Some("bert-wordpiece-v1")
        {
            return Err(Error::Malformed);
        }
        let number = |key| {
            get(key)?
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or(Error::Malformed)
        };
        let context = number("bert.context_length")? as usize;
        let vocab = get("tokenizer.ggml.tokens")?
            .as_array()
            .ok_or(Error::Malformed)?;
        if !(2..=512).contains(&context) || !(5..=1_048_576).contains(&vocab.len()) {
            return Err(Error::Malformed);
        }
        let mut pieces = HashMap::with_capacity(vocab.len());
        for (i, piece) in vocab.iter().enumerate() {
            let name = piece.as_str().ok_or(Error::Malformed)?;
            if name.is_empty()
                || name.len() > 512
                || pieces.insert(name.to_owned(), i as u32).is_some()
            {
                return Err(Error::Malformed);
            }
        }
        let start = number("tokenizer.ggml.cls_token_id")?;
        let end = number("tokenizer.ggml.separator_token_id")?;
        let unknown = number("tokenizer.ggml.unknown_token_id")?;
        let mut special = Vec::new();
        for id in [
            start,
            end,
            unknown,
            number("tokenizer.ggml.padding_token_id")?,
            number("tokenizer.ggml.mask_token_id")?,
        ] {
            let name = vocab
                .get(id as usize)
                .and_then(Value::as_str)
                .ok_or(Error::Malformed)?;
            if special.iter().any(|(_, other)| *other == id) {
                return Err(Error::Malformed);
            }
            special.push((name.to_string(), id));
        }
        special.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        let mut rules = Vec::new();
        for line in get("tokenizer.bert.normalization")?
            .as_str()
            .ok_or(Error::Malformed)?
            .lines()
        {
            let rule = Rule::read(line).ok_or(Error::Malformed)?;
            if rules.len() >= 65_536
                || rules
                    .last()
                    .is_some_and(|prev: &Rule| prev.last >= rule.first)
            {
                return Err(Error::Malformed);
            }
            rules.push(rule);
        }
        Ok(Self {
            pieces,
            special,
            start,
            end,
            unknown,
            context,
            rules,
        })
    }

    pub fn vocabulary(&self) -> usize {
        self.pieces.len()
    }

    /// Preserve added tokens before cleaning. Reserve space for both
    /// delimiters, including for the empty string. Never return a prefix.
    pub fn encode(&self, text: &str) -> Result<Vec<u32>, Error> {
        if text.len() > 64 * 1024 {
            return Err(Error::TooLong);
        }
        let mut ids = vec![self.start];
        let mut clean = String::new();
        for (plain, special) in split_special(&self.special, text) {
            if let Some(id) = special {
                ids.push(id);
            } else {
                clean.clear();
                for c in plain.chars() {
                    let code = c as u32;
                    let i = self.rules.partition_point(|r| r.last < code);
                    match self.rules.get(i).filter(|r| r.first <= code) {
                        None => clean.push(c),
                        Some(Rule {
                            replacement: Some(s),
                            ..
                        }) => clean.push_str(s),
                        Some(_) => clean.extend([' ', c, ' ']),
                    }
                }
                for word in clean.split_whitespace() {
                    self.word(word, &mut ids);
                    if ids.len() >= self.context {
                        return Err(Error::TooLong);
                    }
                }
            }
            if ids.len() >= self.context {
                return Err(Error::TooLong);
            }
        }
        ids.push(self.end);
        Ok(ids)
    }

    /// Greedy longest match. Failure on a suffix replaces the *whole*
    /// word with one unknown ID, even after several successful pieces.
    fn word(&self, mut rest: &str, ids: &mut Vec<u32>) {
        if rest.chars().count() > 100 {
            ids.push(self.unknown);
            return;
        }
        let before = ids.len();
        let mut key = String::with_capacity(rest.len() + 2);
        while !rest.is_empty() {
            key.clear();
            if ids.len() != before {
                key.push_str("##");
            }
            let prefix = key.len();
            key.push_str(rest);
            while key.len() > prefix && !self.pieces.contains_key(&key) {
                key.pop();
            }
            if key.len() == prefix {
                ids.truncate(before);
                ids.push(self.unknown);
                return;
            }
            ids.push(self.pieces[&key]);
            rest = &rest[key.len() - prefix..];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> Header {
        let vocab = [
            "[PAD]", "[UNK]", "[CLS]", "[SEP]", "[MASK]", "a", "ab", "##b", "!", "é",
        ];
        let mut metadata = vec![
            ("tokenizer.ggml.model".into(), Value::String("bert".into())),
            (
                "tokenizer.ggml.pre".into(),
                Value::String("bert-wordpiece-v1".into()),
            ),
            (
                "tokenizer.ggml.tokens".into(),
                Value::Array(vocab.map(|s| Value::String(s.into())).to_vec()),
            ),
            (
                "tokenizer.bert.normalization".into(),
                Value::String("0:0:=\n33:33:+\n65:65:=a".into()),
            ),
            ("bert.context_length".into(), Value::U32(6)),
        ];
        for (i, key) in ["padding", "unknown", "cls", "separator", "mask"]
            .iter()
            .enumerate()
        {
            metadata.push((
                format!("tokenizer.ggml.{key}_token_id"),
                Value::U32(i as u32),
            ));
        }
        Header {
            version: 3,
            metadata,
            tensors: vec![],
            data: 0,
        }
    }

    #[test]
    fn boundaries_and_rollback() {
        let wp = WordPiece::new(&header()).unwrap();
        assert_eq!(wp.encode("").unwrap(), [2, 3]);
        assert_eq!(wp.encode("A\0bb!é").unwrap(), [2, 6, 7, 8, 9, 3]);
        assert_eq!(wp.encode("a[MASK]abbx").unwrap(), [2, 5, 4, 1, 3]);
        assert_eq!(wp.encode(&"a".repeat(101)).unwrap(), [2, 1, 3]);
        assert!(wp.encode("a a a a a").is_err());
        assert!(wp.encode(&"[MASK]".repeat(5)).is_err());
        assert!(wp.encode(&" ".repeat(65537)).is_err());
    }

    #[test]
    fn rejects_ambiguous_tables() {
        let mut h = header();
        h.metadata[3].1 = Value::String("1:5:+\n5:6:=".into());
        assert!(WordPiece::new(&h).is_err());
        let mut h = header();
        h.metadata.last_mut().unwrap().1 = Value::U32(0);
        assert!(WordPiece::new(&h).is_err());
    }
}
