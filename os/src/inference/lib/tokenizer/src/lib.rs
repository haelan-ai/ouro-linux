// SPDX-License-Identifier: MPL-2.0

//! Text to a model's tokens and back, from the vocabulary in its GGUF
//! file. Encoders use [WordPiece]. Decoders use a byte-pair encoding from
//! `tokenizer.ggml.model`:
//!
//! - `llama`, sentencepiece's, as Llama 2 and its kind use: each piece has
//!   a score; text is split into characters, then the adjacent pair whose
//!   joined piece scores highest is merged, again and again, until no
//!   pair joins into a piece. Spaces are written `▁`, the text gets one in
//!   front, and a character no piece holds is spelled with byte tokens,
//!   `<0x41>`.
//! - `gpt2`, byte-level, as GPT-2, SmolLM and many newer models use: the
//!   text is first split into words by a pattern (`tokenizer.ggml.pre`
//!   names which), each word's UTF-8 bytes are written as characters by
//!   GPT-2's table, so every byte has a piece, and the pair ranked first
//!   in the file's list of merges is merged, again and again.
//!
//! In both, control and added tokens written in the text, such as
//! `<|im_start|>`, are those tokens, not their spelling.

pub mod effort;
mod wordpiece;
pub use wordpiece::WordPiece;

#[cfg(test)]
mod tests;

use std::{collections::HashMap, fmt};

use gguf::{Header, Value};

/// How sentencepiece writes a space.
const SPACE: char = '\u{2581}';

/// Why a vocabulary couldn't be read.
#[derive(Debug, PartialEq)]
pub enum Error {
    /// A key the vocabulary needs isn't in the file's metadata, or has the
    /// wrong type.
    Missing(&'static str),
    /// An encoding, or a byte-level encoding's word pattern, this
    /// tokenizer doesn't know yet, by the file's name.
    Model(String),
    /// The token list, scores and kinds don't line up, a merge names a
    /// piece that isn't there, or an ID is past the list's end.
    Malformed,
    /// Truncating input would change the passage being represented.
    TooLong,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Missing(key) => write!(f, "the model has no {key}"),
            Error::Model(model) => write!(f, "the {model} tokenizer isn't supported yet"),
            Error::TooLong => write!(f, "the text exceeds the encoder input limit"),
            Error::Malformed => write!(f, "the model's vocabulary is malformed"),
        }
    }
}

impl std::error::Error for Error {}

/// `text` cut where control and added tokens are written in it, each
/// cut with its token.
fn split_special<'a>(special: &[(String, u32)], text: &'a str) -> Vec<(&'a str, Option<u32>)> {
    let mut parts = Vec::new();
    let (mut start, mut at) = (0, 0);
    while at < text.len() {
        let rest = &text[at..];
        match special.iter().find(|(s, _)| rest.starts_with(s.as_str())) {
            Some((s, id)) => {
                if start < at {
                    parts.push((&text[start..at], None));
                }
                parts.push((&text[at..at + s.len()], Some(*id)));
                at += s.len();
                start = at;
            }
            None => at += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    if start < text.len() {
        parts.push((&text[start..], None));
    }
    parts
}

/// What a token is, sentencepiece's kinds as GGUF numbers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A piece of text.
    Normal,
    /// Stands for what the vocabulary can't spell, `<unk>`.
    Unknown,
    /// Marks structure, never text, such as `<s>` and `<|im_end|>`.
    Control,
    /// One byte, for text no piece holds.
    Byte,
    /// A piece the model's makers added to the vocabulary.
    Defined,
    Unused,
}

impl Kind {
    fn from_code(code: u64) -> Kind {
        match code {
            2 => Kind::Unknown,
            3 => Kind::Control,
            4 => Kind::Defined,
            5 => Kind::Unused,
            6 => Kind::Byte,
            _ => Kind::Normal,
        }
    }
}

/// How words become pieces.
enum Encoding {
    /// Sentencepiece's: each piece's score, and whether text gets a space
    /// in front.
    Scores { scores: Vec<f32>, prefix: bool },
    /// Byte-level: each merge's rank, by its two pieces, and how text is
    /// split into words.
    Merges {
        ranks: HashMap<(String, String), usize>,
        words: Words,
        /// Whether a word that is a token whole is that token, merged no
        /// further (tiktoken's encoding, `ignore_merges`).
        whole: bool,
    },
}

/// The patterns byte-level vocabularies split text into words by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Words {
    /// GPT-2's: contractions, letters, numbers, other marks, each with the
    /// space before it, and runs of white space.
    Gpt2,
    /// SmolLM's: each digit alone, then GPT-2's.
    Digits,
    /// Llama 3's: contractions in any case, letters with the mark before
    /// them, numbers up to three digits, other marks with the space before
    /// and the line breaks after, and white space.
    Llama3,
    /// Qwen's: Llama 3's, but each digit alone.
    Qwen2,
    /// Qwen 3.5's and 4's: Qwen's, with combining marks counted with
    /// letters.
    Qwen35,
    /// Tekken's case-sensitive words and right-aligned groups of digits.
    TekkenNum3,
}

/// A part of a text to encode ([`Tokenizer::encode_parts`]): the caller's
/// own, whose control and added tokens written in it are read as those
/// tokens, or plain, text it was handed, whose are text. Plain text never
/// gives a control or added token, whatever the vocabulary, so words handed
/// to a model, such as a record's value or a person's question, can't
/// forge its turns: indirect prompt injection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part<'a> {
    Own(&'a str),
    Plain(&'a str),
}

/// A model's vocabulary.
pub struct Tokenizer {
    pieces: Vec<String>,
    kinds: Vec<Kind>,
    encoding: Encoding,
    /// Each piece that text can be made of, by its text.
    ids: HashMap<String, u32>,
    /// Control and added tokens, by their text, longest first.
    special: Vec<(String, u32)>,
    /// The byte token for each byte, where the vocabulary has one.
    bytes: [Option<u32>; 256],
    /// The token that starts a sequence.
    pub bos: u32,
    /// The token that ends one, or a turn.
    pub eos: u32,
    /// Whether a prompt starts with `bos`, as the model was trained.
    pub add_bos: bool,
    /// The chat template the file gives, which says how the model was
    /// taught to talk, where it gives one.
    pub template: Option<String>,
    unknown: Option<u32>,
}

impl Tokenizer {
    /// The vocabulary in a GGUF file's metadata.
    pub fn new(header: &Header) -> Result<Tokenizer, Error> {
        let get = |key: &'static str| header.get(key).ok_or(Error::Missing(key));
        let id = |key: &'static str| -> Result<u32, Error> {
            let value = get(key)?.as_u64().ok_or(Error::Missing(key))?;
            u32::try_from(value).map_err(|_| Error::Malformed)
        };
        let flag = |key: &str| match header.get(key) {
            Some(Value::Bool(b)) => Some(*b),
            _ => None,
        };
        let array = |key: &'static str| get(key)?.as_array().ok_or(Error::Missing(key));
        let model = get("tokenizer.ggml.model")?
            .as_str()
            .ok_or(Error::Missing("tokenizer.ggml.model"))?;

        let pieces: Vec<String> = array("tokenizer.ggml.tokens")?
            .iter()
            .map(|v| v.as_str().map(str::to_owned).ok_or(Error::Malformed))
            .collect::<Result<_, _>>()?;
        let kinds: Vec<Kind> = match header.get("tokenizer.ggml.token_type") {
            Some(value) => value
                .as_array()
                .ok_or(Error::Malformed)?
                .iter()
                .map(|v| v.as_u64().map(Kind::from_code).ok_or(Error::Malformed))
                .collect::<Result<_, _>>()?,
            None => pieces
                .iter()
                .map(|p| match (model, byte(p)) {
                    ("llama", Some(_)) => Kind::Byte,
                    _ => Kind::Normal,
                })
                .collect(),
        };
        if kinds.len() != pieces.len() {
            return Err(Error::Malformed);
        }

        let (encoding, add_bos) = match model {
            "llama" => {
                let scores: Vec<f32> = array("tokenizer.ggml.scores")?
                    .iter()
                    .map(|v| v.as_f64().map(|s| s as f32).ok_or(Error::Malformed))
                    .collect::<Result<_, _>>()?;
                if scores.len() != pieces.len() {
                    return Err(Error::Malformed);
                }
                let prefix = flag("tokenizer.ggml.add_space_prefix") != Some(false);
                (Encoding::Scores { scores, prefix }, true)
            }
            "gpt2" => {
                let pre = header
                    .get("tokenizer.ggml.pre")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default");
                let words = match pre {
                    "default" | "gpt2" => Words::Gpt2,
                    "smollm" => Words::Digits,
                    "llama-bpe" => Words::Llama3,
                    "qwen2" => Words::Qwen2,
                    "qwen35" | "qwen4" => Words::Qwen35,
                    "tekken-num3" => Words::TekkenNum3,
                    other => return Err(Error::Model(format!("gpt2 ({other} words)"))),
                };
                // Tiktoken vocabularies take a whole word if it exists.
                let whole = matches!(pre, "qwen4" | "tekken-num3");
                let mut ranks = HashMap::new();
                for (rank, merge) in array("tokenizer.ggml.merges")?.iter().enumerate() {
                    let (left, right) = merge
                        .as_str()
                        .and_then(|m| m.split_once(' '))
                        .ok_or(Error::Malformed)?;
                    ranks.insert((left.to_owned(), right.to_owned()), rank);
                }
                // Some byte-level tokenizers start each sequence with BOS.
                (
                    Encoding::Merges {
                        ranks,
                        words,
                        whole,
                    },
                    matches!(words, Words::Llama3 | Words::TekkenNum3),
                )
            }
            other => return Err(Error::Model(other.into())),
        };

        let mut ids = HashMap::new();
        let mut special = Vec::new();
        let mut bytes = [None; 256];
        for (i, (piece, kind)) in pieces.iter().zip(&kinds).enumerate() {
            let i = i as u32;
            match kind {
                Kind::Normal => {
                    ids.insert(piece.clone(), i);
                }
                // Added pieces are text too; control tokens never come of
                // merging, only of being written whole.
                Kind::Defined if !piece.is_empty() => {
                    ids.insert(piece.clone(), i);
                    special.push((piece.clone(), i));
                }
                Kind::Control if !piece.is_empty() => special.push((piece.clone(), i)),
                Kind::Byte => {
                    if let Some(b) = byte(piece) {
                        bytes[usize::from(b)] = Some(i);
                    }
                }
                _ => {}
            }
        }
        special.sort_by_key(|(text, _)| std::cmp::Reverse(text.len()));

        let unknown = match header.get("tokenizer.ggml.unknown_token_id") {
            Some(_) => Some(id("tokenizer.ggml.unknown_token_id")?),
            None => None,
        };
        // A vocabulary that never starts a text with a token (Qwen 4's)
        // may name none; its end of text stands in, never added.
        let add_bos = flag("tokenizer.ggml.add_bos_token").unwrap_or(add_bos);
        let bos = match header.get("tokenizer.ggml.bos_token_id") {
            None if !add_bos => id("tokenizer.ggml.eos_token_id")?,
            _ => id("tokenizer.ggml.bos_token_id")?,
        };
        let tokenizer = Tokenizer {
            bos,
            eos: id("tokenizer.ggml.eos_token_id")?,
            add_bos,
            template: header
                .get("tokenizer.chat_template")
                .and_then(|v| v.as_str())
                .map(str::to_owned),
            pieces,
            kinds,
            encoding,
            ids,
            special,
            bytes,
            unknown,
        };
        let count = tokenizer.pieces.len() as u32;
        if [tokenizer.bos, tokenizer.eos]
            .iter()
            .chain(&tokenizer.unknown)
            .any(|&t| t >= count)
        {
            return Err(Error::Malformed);
        }
        Ok(tokenizer)
    }

    /// How many tokens the vocabulary has.
    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// Whether `token` marks structure rather than text, such as the end
    /// of a turn: generation stops at one.
    pub fn is_control(&self, token: u32) -> bool {
        self.kinds.get(token as usize) == Some(&Kind::Control)
    }

    /// Text's tokens, without `bos` in front: a prompt starts with it when
    /// `add_bos` says so. Control and added tokens written in the text are
    /// those tokens: for text the caller wrote, such as a chat format's
    /// markers.
    pub fn encode(&self, text: &str) -> Vec<u32> {
        self.encode_parts(&[Part::Own(text)])
    }

    /// Text's tokens, as [`encode`](Self::encode), but a control or added
    /// token written in it is text, never that token: for text the caller
    /// didn't write, such as a record's value or a person's words.
    pub fn encode_plain(&self, text: &str) -> Vec<u32> {
        self.encode_parts(&[Part::Plain(text)])
    }

    /// Text given in parts, each the caller's own or plain, as one text's
    /// tokens: a control or added token written in an own part is that
    /// token, in a plain part it is text, and one spelled across two parts
    /// is never read. The text between control tokens is encoded whole,
    /// whatever parts it runs across, so text whose plain parts hold no
    /// such token gives exactly the tokens [`encode`](Self::encode) gives
    /// it all.
    pub fn encode_parts(&self, parts: &[Part]) -> Vec<u32> {
        let mut tokens = Vec::new();
        let mut first = true;
        // The text between control tokens, and where it came from: the one
        // own part it lies wholly inside, or none once it holds plain text
        // or text of two parts, which is guarded.
        let mut run = String::new();
        let mut from: Option<Option<usize>> = None;
        let flush = |run: &mut String,
                     from: &mut Option<Option<usize>>,
                     tokens: &mut Vec<u32>,
                     first: &mut bool| {
            if !run.is_empty() {
                let guarded = from.is_some_and(|part| part.is_none());
                tokens.extend(self.encode_text(run, *first, guarded));
                *first = false;
                run.clear();
            }
            *from = None;
        };
        let add =
            |run: &mut String, from: &mut Option<Option<usize>>, text: &str, own: Option<usize>| {
                *from = match *from {
                    None => Some(own),
                    Some(part) if part == own => Some(part),
                    Some(_) => Some(None),
                };
                run.push_str(text);
            };
        for (at, part) in parts.iter().enumerate() {
            match part {
                Part::Plain(text) => add(&mut run, &mut from, text, None),
                Part::Own(text) => {
                    for (piece, special) in split_special(&self.special, text) {
                        match special {
                            Some(id) => {
                                flush(&mut run, &mut from, &mut tokens, &mut first);
                                tokens.push(id);
                                first = false;
                            }
                            None => add(&mut run, &mut from, piece, Some(at)),
                        }
                    }
                }
            }
        }
        flush(&mut run, &mut from, &mut tokens, &mut first);
        tokens
    }

    /// Plain text's tokens; `first` says it starts the text, where
    /// sentencepiece puts its space; `guarded`, that it isn't wholly one
    /// part of the caller's own, so it never gives a control or added
    /// token.
    fn encode_text(&self, text: &str, first: bool, guarded: bool) -> Vec<u32> {
        if text.is_empty() {
            return Vec::new();
        }
        match &self.encoding {
            Encoding::Scores { scores, prefix } => {
                let mut normalized = String::with_capacity(text.len() + 3);
                if *prefix && first {
                    normalized.push(SPACE);
                }
                normalized.extend(text.chars().map(|c| if c == ' ' { SPACE } else { c }));
                let symbols = self.merge_by_score(&normalized, scores);
                let mut tokens = Vec::with_capacity(symbols.len());
                for symbol in &symbols {
                    self.symbol(symbol, guarded, &mut tokens, &|text| {
                        text.bytes()
                            .filter_map(|b| self.bytes[usize::from(b)].or(self.unknown))
                            .collect()
                    });
                }
                tokens
            }
            Encoding::Merges {
                ranks,
                words,
                whole,
            } => {
                let table = byte_table();
                let mut tokens = Vec::new();
                for word in split_words(text, *words) {
                    let spelled: String = word.bytes().map(|b| table[usize::from(b)]).collect();
                    if *whole
                        && let Some(&id) = self.ids.get(&spelled)
                        && !(guarded && self.is_special(id))
                    {
                        tokens.push(id);
                        continue;
                    }
                    for symbol in merge_by_rank(&spelled, ranks) {
                        self.symbol(&symbol, guarded, &mut tokens, &|_| {
                            self.unknown.into_iter().collect()
                        });
                    }
                }
                tokens
            }
        }
    }

    /// A merged symbol's token, or as `missing` spells a symbol the
    /// vocabulary hasn't got; but, `guarded`, never a control or added
    /// token: text that isn't wholly the caller's own reaches one only by
    /// merging its spelling, which then goes a character at a time instead.
    fn symbol(
        &self,
        symbol: &str,
        guarded: bool,
        tokens: &mut Vec<u32>,
        missing: &dyn Fn(&str) -> Vec<u32>,
    ) {
        match self.ids.get(symbol) {
            Some(&id) if !(guarded && self.is_special(id)) => tokens.push(id),
            Some(_) if symbol.chars().nth(1).is_some() => {
                for c in symbol.chars() {
                    self.symbol(c.encode_utf8(&mut [0; 4]), guarded, tokens, missing);
                }
            }
            Some(_) | None => tokens.extend(missing(symbol)),
        }
    }

    /// Whether `token` is a control or added token: one text gives only
    /// where it is the caller's own ([`Part::Own`]).
    pub fn is_special(&self, token: u32) -> bool {
        matches!(
            self.kinds.get(token as usize),
            Some(Kind::Control | Kind::Defined)
        )
    }

    /// Sentencepiece's merging: the best-scoring adjacent pair, the first
    /// of equals, until no pair joins into a piece. Prompts are short, so
    /// each pass looks at every pair.
    fn merge_by_score(&self, text: &str, scores: &[f32]) -> Vec<String> {
        let mut symbols: Vec<String> = text.chars().map(String::from).collect();
        let mut joined = String::new();
        loop {
            let mut best: Option<(usize, f32)> = None;
            for i in 0..symbols.len().saturating_sub(1) {
                joined.clear();
                joined.push_str(&symbols[i]);
                joined.push_str(&symbols[i + 1]);
                if let Some(&id) = self.ids.get(&joined) {
                    let score = scores[id as usize];
                    if best.is_none_or(|(_, s)| score > s) {
                        best = Some((i, score));
                    }
                }
            }
            let Some((i, _)) = best else { break };
            let next = symbols.remove(i + 1);
            symbols[i].push_str(&next);
        }
        symbols
    }

    /// A token's text as bytes: a byte token is its byte, which may be part
    /// of a character the next tokens finish; a control token is nothing.
    pub fn piece(&self, token: u32) -> Vec<u8> {
        let i = token as usize;
        let (Some(kind), Some(piece)) = (self.kinds.get(i), self.pieces.get(i)) else {
            return Vec::new();
        };
        match (kind, &self.encoding) {
            (Kind::Control | Kind::Unused, _) => Vec::new(),
            (Kind::Byte, _) => byte(piece).into_iter().collect(),
            (_, Encoding::Scores { .. }) => piece.replace(SPACE, " ").into_bytes(),
            (Kind::Defined, Encoding::Merges { .. }) => piece.clone().into_bytes(),
            (_, Encoding::Merges { .. }) => {
                let table = byte_table();
                piece
                    .chars()
                    .filter_map(|c| table.iter().position(|&t| t == c).map(|b| b as u8))
                    .collect()
            }
        }
    }

    /// Tokens' text, without the space sentencepiece puts in front.
    pub fn decode(&self, tokens: &[u32]) -> String {
        let bytes: Vec<u8> = tokens.iter().flat_map(|&t| self.piece(t)).collect();
        let text = String::from_utf8_lossy(&bytes);
        match (&self.encoding, text.strip_prefix(' ')) {
            (Encoding::Scores { prefix: true, .. }, Some(rest)) => rest.to_owned(),
            _ => text.into_owned(),
        }
    }
}

/// The byte a byte token such as `<0x0A>` stands for.
fn byte(piece: &str) -> Option<u8> {
    let hex = piece.strip_prefix("<0x")?.strip_suffix('>')?;
    (hex.len() == 2).then(|| u8::from_str_radix(hex, 16).ok())?
}

/// GPT-2's table of a character for each byte: printable ones stand for
/// themselves, and the rest, space included, take the characters from 256
/// on, in order, so `Ġ` is a space.
fn byte_table() -> [char; 256] {
    let mut table = ['\0'; 256];
    let mut next = 256;
    for (b, c) in table.iter_mut().enumerate() {
        let printable = matches!(b, 33..=126 | 161..=172 | 174..=255);
        *c = if printable {
            char::from(b as u8)
        } else {
            let c = char::from_u32(next).expect("256 to 323 are characters");
            next += 1;
            c
        };
    }
    table
}

/// Byte-level merging: the adjacent pair ranked first in the merges, the
/// first of equals, until no pair is a merge.
fn merge_by_rank(word: &str, ranks: &HashMap<(String, String), usize>) -> Vec<String> {
    let mut symbols: Vec<String> = word.chars().map(String::from).collect();
    loop {
        let mut best: Option<(usize, usize)> = None;
        for i in 0..symbols.len().saturating_sub(1) {
            let pair = (symbols[i].clone(), symbols[i + 1].clone());
            if let Some(&rank) = ranks.get(&pair)
                && best.is_none_or(|(_, r)| rank < r)
            {
                best = Some((i, rank));
            }
        }
        let Some((i, _)) = best else { break };
        let next = symbols.remove(i + 1);
        symbols[i].push_str(&next);
    }
    symbols
}

/// `text` split into words by `words`' pattern.
fn split_words(text: &str, words: Words) -> Vec<&str> {
    match words {
        Words::Gpt2 => gpt2_words(text),
        Words::Digits => digits(text).into_iter().flat_map(gpt2_words).collect(),
        _ => unicode_words(text, words),
    }
}

/// Llama 3's words, as its pattern finds them:
/// `(?i:'s|'t|'re|'ve|'m|'ll|'d)|[^\r\n\p{L}\p{N}]?\p{L}+|\p{N}{1,3}|
/// ?[^\s\p{L}\p{N}]+[\r\n]*|\s*[\r\n]+|\s+(?!\S)|\s+`, numbers up to
/// `digits` long (Qwen's pattern is the same with `\p{N}`, one), and where
/// `marks`, combining marks counted with letters (`[\p{L}\p{M}]+`, Qwen
/// 3.5's).
fn unicode_words(text: &str, pattern: Words) -> Vec<&str> {
    let tekken = pattern == Words::TekkenNum3;
    let digits = if pattern == Words::Llama3 { 3 } else { 1 };
    let marks = tekken || pattern == Words::Qwen35;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let at = |i: usize| chars.get(i).map_or(text.len(), |&(at, _)| at);
    let letter = |i: usize| {
        chars
            .get(i)
            .is_some_and(|&(_, c)| c.is_alphabetic() || (marks && mark(c)))
    };
    let number = |i: usize| chars.get(i).is_some_and(|&(_, c)| c.is_numeric());
    let space = |i: usize| chars.get(i).is_some_and(|&(_, c)| c.is_whitespace());
    let other = |i: usize| i < chars.len() && !letter(i) && !number(i) && !space(i);
    let line = |i: usize| chars.get(i).is_some_and(|&(_, c)| c == '\r' || c == '\n');
    let run = |mut i: usize, keep: &dyn Fn(usize) -> bool| {
        while keep(i) {
            i += 1;
        }
        i
    };
    let mut words = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i].1;
        // Scan each number once. The short group is at the left.
        if tekken && number(i) {
            let end = run(i, &number);
            while i < end {
                let next = i + 1 + (end - i - 1) % 3;
                words.push(&text[at(i)..at(next)]);
                i = next;
            }
            continue;
        }
        let end = 'word: {
            // A contraction, in any case.
            if !tekken && c == '\'' {
                let rest = text[at(i + 1)..].to_lowercase();
                if ["re", "ve", "ll"].iter().any(|s| rest.starts_with(s)) {
                    break 'word i + 3;
                }
                if ["s", "t", "m", "d"].iter().any(|s| rest.starts_with(s)) {
                    break 'word i + 2;
                }
            }
            // Letters, with one mark before them that isn't a line break,
            // a letter or a number.
            let start = if !letter(i) && !line(i) && !number(i) {
                i + 1
            } else {
                i
            };
            if letter(start) {
                if tekken {
                    // Leading capitals and then lowercase letters. Uncased
                    // letters and combining marks can join either run.
                    let lower = run(start, &|j| letter(j) && !chars[j].1.is_lowercase());
                    break 'word run(lower, &|j| letter(j) && !chars[j].1.is_uppercase());
                }
                break 'word run(start, &letter);
            }
            // Up to `digits` digits.
            if number(i) {
                let mut end = i;
                while end < i + digits && number(end) {
                    end += 1;
                }
                break 'word end;
            }
            // Other marks, with a space before and line breaks after.
            let start = if c == ' ' && other(i + 1) { i + 1 } else { i };
            if other(start) {
                break 'word run(run(start, &other), &|j| {
                    line(j) || (tekken && chars.get(j).is_some_and(|&(_, c)| c == '/'))
                });
            }
            // White space up to its last line break, if it has one.
            let spaces = run(i, &space);
            if let Some(last) = (i..spaces).rev().find(|&j| line(j)) {
                break 'word last + 1;
            }
            // Else all of it at the end, or all but the last before more.
            if spaces < chars.len() && spaces - i > 1 {
                spaces - 1
            } else {
                spaces
            }
        };
        words.push(&text[at(i)..at(end)]);
        i = end;
    }
    words
}

/// Whether `c` is a combining mark (`\p{M}`), from the blocks that hold
/// them: what `char::is_alphabetic` doesn't already count, such as the
/// accents of Latin, Greek and Cyrillic, Hebrew's points and Arabic's
/// vowels, combining marks for symbols, and the variation selectors.
fn mark(c: char) -> bool {
    matches!(
        c,
        '\u{0300}'..='\u{036F}'
            | '\u{0483}'..='\u{0489}'
            | '\u{0591}'..='\u{05BD}'
            | '\u{05BF}'
            | '\u{05C1}'..='\u{05C2}'
            | '\u{05C4}'..='\u{05C5}'
            | '\u{05C7}'
            | '\u{0610}'..='\u{061A}'
            | '\u{064B}'..='\u{065F}'
            | '\u{0670}'
            | '\u{06D6}'..='\u{06DC}'
            | '\u{06DF}'..='\u{06E4}'
            | '\u{06E7}'..='\u{06E8}'
            | '\u{06EA}'..='\u{06ED}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{302A}'..='\u{302F}'
            | '\u{3099}'..='\u{309A}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FE20}'..='\u{FE2F}'
    )
}

/// `text` with each digit cut out on its own, as `\p{N}` splits it.
fn digits(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    for (at, c) in text.char_indices() {
        if c.is_numeric() {
            if start < at {
                parts.push(&text[start..at]);
            }
            parts.push(&text[at..at + c.len_utf8()]);
            start = at + c.len_utf8();
        }
    }
    if start < text.len() {
        parts.push(&text[start..]);
    }
    parts
}

/// GPT-2's words, as its pattern finds them:
/// `'s|'t|'re|'ve|'m|'ll|'d| ?\p{L}+| ?\p{N}+| ?[^\s\p{L}\p{N}]+|\s+(?!\S)|\s+`.
fn gpt2_words(text: &str) -> Vec<&str> {
    #[derive(PartialEq)]
    enum Class {
        Letter,
        Number,
        Space,
        Other,
    }
    let class = |c: char| {
        if c.is_alphabetic() {
            Class::Letter
        } else if c.is_numeric() {
            Class::Number
        } else if c.is_whitespace() {
            Class::Space
        } else {
            Class::Other
        }
    };
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let at = |i: usize| chars.get(i).map_or(text.len(), |&(at, _)| at);
    let mut words = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i].1;
        // A contraction.
        if c == '\'' {
            let rest = &text[chars[i].0 + 1..];
            let long = ["re", "ve", "ll"].iter().any(|s| rest.starts_with(s));
            let short = ["s", "t", "m", "d"].iter().any(|s| rest.starts_with(s));
            if long || short {
                let end = i + if long { 3 } else { 2 };
                words.push(&text[at(i)..at(end)]);
                i = end;
                continue;
            }
        }
        // A run of one class, with the space before it.
        let start = if c == ' '
            && chars
                .get(i + 1)
                .is_some_and(|&(_, n)| class(n) != Class::Space)
        {
            i + 1
        } else {
            i
        };
        let kind = class(chars[start].1);
        if kind != Class::Space {
            let mut end = start + 1;
            while end < chars.len() && class(chars[end].1) == kind {
                end += 1;
            }
            words.push(&text[at(i)..at(end)]);
            i = end;
            continue;
        }
        // White space: all of it at the end, else all but the last, which
        // goes with what follows; one alone stands alone.
        let mut end = i + 1;
        while end < chars.len() && class(chars[end].1) == Class::Space {
            end += 1;
        }
        if end < chars.len() && end - i > 1 {
            end -= 1;
        }
        words.push(&text[at(i)..at(end)]);
        i = end;
    }
    words
}
