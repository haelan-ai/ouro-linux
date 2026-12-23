// SPDX-License-Identifier: MPL-2.0

//! Grammar-constrained sampling: what a model writes, held to a shape. A
//! [`Matcher`] reads JSON a byte at a time against a [`Schema`], a config
//! kind's (from its `Shape`, or the `.schema` it publishes) or a tool
//! call's, and refuses any byte that couldn't lead to a value of that
//! schema: a field it doesn't name, a second of the same field, a missing
//! required one, one out of order where order is asked, a word where a
//! number goes, text its format refuses or a choice doesn't hold. Before
//! each token is sampled, [`Matcher::mask`] takes out every token whose
//! bytes the matcher would refuse, and the end of text until the value is
//! whole, so the model can only write a valid value, however small it
//! is. A matcher can let a line of the model's own words come first, its
//! reasoning, before the value. [`parse`] reads the JSON back as a config
//! value.
//!
//! JSON, not YAML, since it's what models are taught to write for tools,
//! and its structure is in its punctuation, not in indentation.

mod formats;
mod json;
mod schema;
mod tagged;
#[cfg(test)]
mod tests;

pub use json::parse;
pub use schema::{Format, MASK, Property, Schema};

/// The longest text a value or key may be, in bytes.
const TEXT: usize = 4096;
/// The longest line of reasoning before a value, in bytes.
const PREAMBLE: usize = 600;
/// The most whitespace in a row, so a model can't pad forever.
const SPACES: u8 = 16;
/// The most digits a number may have: an i64's.
const DIGITS: usize = 19;

/// Where reading a JSON value of a schema has got to.
#[derive(Clone)]
pub struct Matcher<'a> {
    /// What's open, innermost last; empty once the value is whole.
    stack: Vec<Frame<'a>>,
    /// Whitespace in a row so far.
    spaces: u8,
    /// Where the call is written in tags (Qwen 4's), not JSON: what reads
    /// them into the JSON the rest of the matcher holds to its schema.
    tagged: Option<tagged::Tagged>,
}

#[derive(Clone)]
enum Frame<'a> {
    /// A line of the model's own words, this long so far, before the value
    /// below it: anything but `{` and control characters, ended by a line
    /// break once it has a word.
    Preamble(usize),
    /// A value of this schema, not started.
    Value(&'a Schema),
    /// An object: its fields, which are written, the last written, and
    /// what's next.
    Map {
        fields: Fields<'a>,
        written: u64,
        last: Option<usize>,
        next: MapNext,
    },
    /// An array of these items, and what's next.
    List { item: &'a Schema, next: ListNext },
    /// A string, open: a key, a choice, or text checked by its format,
    /// whose text is kept; any other text is only counted.
    Text {
        role: Role<'a>,
        text: Vec<u8>,
        length: usize,
        escape: Escape,
    },
    /// A whole number, its text so far.
    Number { text: Vec<u8>, min: i64, max: i64 },
    /// The rest of `true` or `false`.
    Word(&'static [u8]),
}

/// An object's fields: a schema's, or a call's, whose parameters are the
/// chosen tool's.
#[derive(Clone, Copy)]
enum Fields<'a> {
    Of {
        properties: &'a [Property],
        ordered: bool,
    },
    Call {
        names: &'a Schema,
        tools: &'a [Schema],
        key: &'static str,
        chosen: Option<usize>,
    },
}

impl<'a> Fields<'a> {
    fn len(&self) -> usize {
        match self {
            Fields::Of { properties, .. } => properties.len(),
            Fields::Call { .. } => 2,
        }
    }

    fn name(&self, i: usize) -> &str {
        match self {
            Fields::Of { properties, .. } => &properties[i].name,
            Fields::Call { key, .. } => ["name", key][i],
        }
    }

    fn required(&self, i: usize) -> bool {
        match self {
            Fields::Of { properties, .. } => properties[i].required,
            Fields::Call { .. } => true,
        }
    }

    fn ordered(&self) -> bool {
        match self {
            Fields::Of { ordered, .. } => *ordered,
            Fields::Call { .. } => true,
        }
    }

    fn schema(&self, i: usize) -> Option<&'a Schema> {
        match *self {
            Fields::Of { properties, .. } => Some(&properties[i].schema),
            Fields::Call { names, .. } if i == 0 => Some(names),
            Fields::Call { tools, chosen, .. } => chosen.map(|c| &tools[c]),
        }
    }

    /// Whether field `i` may come next, after those `written`, the last
    /// `last`: any not written yet, or in order, one after the last and
    /// no further than the next required one.
    fn may_come(&self, i: usize, written: u64, last: Option<usize>) -> bool {
        if written & (1 << i) != 0 {
            return false;
        }
        if !self.ordered() {
            return true;
        }
        let from = last.map_or(0, |l| l + 1);
        i >= from && !(from..i).any(|j| self.required(j))
    }
}

#[derive(Clone, Copy)]
enum MapNext {
    /// A key or the end, after `{`.
    KeyOrEnd,
    /// A key, after `,`.
    Key,
    /// `:`, after the key of this field.
    Colon(usize),
    /// `,` or the end, after a value.
    CommaOrEnd,
}

#[derive(Clone, Copy)]
enum ListNext {
    ItemOrEnd,
    Item,
    CommaOrEnd,
}

#[derive(Clone, Copy)]
enum Role<'a> {
    Key,
    Text(Option<&'a Format>),
    Choice(&'a [String]),
}

#[derive(Clone, Copy, PartialEq)]
enum Escape {
    None,
    /// After `\`.
    Started,
    /// In `\u`, this many hex digits read.
    Unicode(u8),
}

impl<'a> Matcher<'a> {
    /// A matcher for one JSON value of `schema`.
    pub fn new(schema: &'a Schema) -> Matcher<'a> {
        Matcher {
            stack: vec![Frame::Value(schema)],
            spaces: 0,
            tagged: None,
        }
    }

    /// A matcher for a tool call of `schema` (a `Schema::Call`) written in
    /// tags, as Qwen 4 writes one inside `<tool_call>`:
    /// `<function=NAME>\n`, then each parameter as `<parameter=KEY>\n`,
    /// its value (text as it is, anything else as JSON), `\n</parameter>\n`,
    /// then `</function>`. It holds the call to the schema as a JSON one
    /// is, and [`Matcher::json`] gives it as JSON.
    pub fn tagged(schema: &'a Schema) -> Matcher<'a> {
        let key = match schema {
            Schema::Call { key, .. } => *key,
            _ => "arguments",
        };
        Matcher {
            stack: vec![Frame::Value(schema)],
            spaces: 0,
            tagged: Some(tagged::Tagged::new(key)),
        }
    }

    /// The JSON a tagged call reads as, so far.
    pub fn json(&self) -> Option<String> {
        self.tagged
            .as_ref()
            .map(|t| String::from_utf8_lossy(t.json()).into_owned())
    }

    /// A matcher for a line of the model's reasoning, then one JSON value
    /// of `schema`.
    pub fn reasoning_first(schema: &'a Schema) -> Matcher<'a> {
        Matcher {
            stack: vec![Frame::Value(schema), Frame::Preamble(0)],
            spaces: 0,
            tagged: None,
        }
    }

    /// Whether the value is whole: nothing more may come.
    pub fn is_complete(&self) -> bool {
        self.stack.is_empty() && self.tagged.as_ref().is_none_or(tagged::Tagged::is_done)
    }

    /// Takes `bytes`, if each can come next; otherwise takes none of them
    /// and says no.
    pub fn accept(&mut self, bytes: &[u8]) -> bool {
        let mut next = self.clone();
        if bytes.iter().all(|&b| next.take(b)) {
            *self = next;
            true
        } else {
            false
        }
    }

    /// Whether `bytes` could come next.
    pub fn allows(&self, bytes: &[u8]) -> bool {
        let mut next = self.clone();
        bytes.iter().all(|&b| next.take(b))
    }

    /// Takes one byte as written: in tags, through what reads them; else
    /// as JSON.
    fn take(&mut self, b: u8) -> bool {
        match self.tagged.take() {
            None => self.byte(b),
            Some(mut tagged) => {
                let taken = tagged.take(b, self);
                self.tagged = Some(tagged);
                taken
            }
        }
    }

    /// Whether the JSON `json` could come next, and, when `more`, some
    /// byte of a name after it: what a tag in a call stands for, checked
    /// before the tag is begun.
    pub(crate) fn allows_json(&self, json: &[u8], more: bool) -> bool {
        let mut next = self.clone();
        if !json.iter().all(|&j| next.byte(j)) {
            return false;
        }
        !more || (0x20..0x7f).any(|b| next.clone().byte(b))
    }

    /// Whether the next value is text, written in tags as it is.
    fn wants_text(&self) -> bool {
        matches!(
            self.stack.last(),
            Some(Frame::Value(Schema::Text(_) | Schema::Choice(_)))
        )
    }

    /// Takes one byte, or says it can't come next, leaving the matcher in
    /// no state worth keeping.
    fn byte(&mut self, b: u8) -> bool {
        let space = matches!(b, b' ' | b'\n' | b'\t' | b'\r');
        loop {
            let Some(top) = self.stack.last_mut() else {
                // Nothing may follow a whole value.
                return false;
            };
            let between = matches!(
                top,
                Frame::Value(_) | Frame::Map { .. } | Frame::List { .. }
            );
            if between && space {
                self.spaces += 1;
                return self.spaces <= SPACES;
            }
            if between {
                self.spaces = 0;
            }
            match top {
                Frame::Preamble(length) => {
                    match b {
                        b'\n' if *length > 0 => {
                            self.stack.pop();
                        }
                        b'{' | 0..=0x1f => return false,
                        // Words, not padding: it can't start with a space.
                        b' ' if *length == 0 => return false,
                        _ => {
                            *length += 1;
                            return *length <= PREAMBLE;
                        }
                    }
                    return true;
                }
                Frame::Value(schema) => {
                    let text = |role| Frame::Text {
                        role,
                        text: Vec::new(),
                        length: 0,
                        escape: Escape::None,
                    };
                    let frame = match (&**schema, b) {
                        (Schema::Text(format), b'"') => text(Role::Text(format.as_ref())),
                        (Schema::Choice(options), b'"') => text(Role::Choice(options)),
                        (Schema::Bool, b't') => Frame::Word(b"rue"),
                        (Schema::Bool, b'f') => Frame::Word(b"alse"),
                        (Schema::Integer { min, max }, b'-' | b'0'..=b'9') => {
                            if b == b'-' && *min >= 0 {
                                return false;
                            }
                            // Its first digit too must be able to end in
                            // range: a leading zero can't grow.
                            if b.is_ascii_digit() && !could_end(&[b], *min, *max) {
                                return false;
                            }
                            Frame::Number {
                                text: vec![b],
                                min: *min,
                                max: *max,
                            }
                        }
                        (Schema::List(item), b'[') => Frame::List {
                            item,
                            next: ListNext::ItemOrEnd,
                        },
                        (Schema::Map { fields, ordered }, b'{') => Frame::Map {
                            fields: Fields::Of {
                                properties: fields,
                                ordered: *ordered,
                            },
                            written: 0,
                            last: None,
                            next: MapNext::KeyOrEnd,
                        },
                        (Schema::Call { names, tools, key }, b'{') => Frame::Map {
                            fields: Fields::Call {
                                names,
                                tools,
                                key,
                                chosen: None,
                            },
                            written: 0,
                            last: None,
                            next: MapNext::KeyOrEnd,
                        },
                        _ => return false,
                    };
                    *top = frame;
                    return true;
                }
                Frame::Word(rest) => {
                    if rest.first() != Some(&b) {
                        return false;
                    }
                    *rest = &rest[1..];
                    if rest.is_empty() {
                        self.stack.pop();
                    }
                    return true;
                }
                Frame::Number { text, min, max } => {
                    if b.is_ascii_digit() {
                        // No digits after a leading zero, and no more than
                        // an i64 holds.
                        let digits = text.iter().filter(|d| d.is_ascii_digit()).count();
                        let zero = text.last() == Some(&b'0') && digits == 1;
                        if zero || digits >= DIGITS {
                            return false;
                        }
                        text.push(b);
                        return could_end(text, *min, *max);
                    }
                    // Anything else ends the number, if it's whole and in
                    // range, and is the next frame's.
                    let number = std::str::from_utf8(text)
                        .ok()
                        .and_then(|t| t.parse::<i64>().ok());
                    if !number.is_some_and(|n| (*min..=*max).contains(&n)) {
                        return false;
                    }
                    self.stack.pop();
                }
                Frame::Text {
                    role,
                    text,
                    length,
                    escape,
                } => {
                    // A byte of the text: counted, and kept if it's needed.
                    let mut keep = |byte: u8, text: &mut Vec<u8>| {
                        *length += 1;
                        if !matches!(role, Role::Text(None)) {
                            text.push(byte);
                        }
                        *length <= TEXT
                    };
                    match *escape {
                        Escape::Started => {
                            let decoded = match b {
                                b'u' => {
                                    *escape = Escape::Unicode(0);
                                    return true;
                                }
                                b'"' | b'\\' | b'/' => b,
                                b'b' => 8,
                                b'f' => 12,
                                b'n' => b'\n',
                                b'r' => b'\r',
                                b't' => b'\t',
                                _ => return false,
                            };
                            *escape = Escape::None;
                            return keep(decoded, text);
                        }
                        Escape::Unicode(n) => {
                            if !b.is_ascii_hexdigit() {
                                return false;
                            }
                            if n < 3 {
                                *escape = Escape::Unicode(n + 1);
                                return true;
                            }
                            // Kept as `?`: no format takes anything but ASCII.
                            *escape = Escape::None;
                            return keep(b'?', text);
                        }
                        Escape::None => {}
                    }
                    match b {
                        b'\\' if !matches!(role, Role::Text(_)) => return false,
                        b'\\' => {
                            *escape = Escape::Started;
                            return true;
                        }
                        0..=0x1f => return false,
                        b'"' => {}
                        _ => {
                            if !keep(b, text) {
                                return false;
                            }
                            let Ok(prefix) = std::str::from_utf8(text) else {
                                // Part of a character: wait for the rest; a
                                // choice, such as the mask `••••••`, by its
                                // bytes so far.
                                return match role {
                                    Role::Choice(options) => {
                                        options.iter().any(|o| o.as_bytes().starts_with(text))
                                    }
                                    Role::Key => false,
                                    _ => true,
                                };
                            };
                            return match *role {
                                // A key must be on its way to a field that
                                // may come next.
                                Role::Key => {
                                    let prefix = prefix.to_owned();
                                    self.key_could_be(&prefix)
                                }
                                Role::Choice(options) => {
                                    options.iter().any(|o| o.starts_with(prefix))
                                }
                                // Checked text, on its way to passing.
                                Role::Text(Some(format)) => match format.prefix {
                                    Some(could_be) => could_be(prefix),
                                    None => {
                                        formats::could_begin(&format.name, prefix).unwrap_or(true)
                                    }
                                },
                                Role::Text(None) => true,
                            };
                        }
                    }
                    // The closing quote.
                    let (role, text) = (*role, std::mem::take(text));
                    self.stack.pop();
                    let Ok(text) = String::from_utf8(text) else {
                        return matches!(role, Role::Text(None));
                    };
                    return match role {
                        Role::Text(None) => true,
                        Role::Text(Some(format)) => match format.check {
                            Some(check) => check(&text).is_ok(),
                            None => formats::is_whole(&format.name, &text).unwrap_or(true),
                        },
                        Role::Choice(options) => match options.iter().position(|o| *o == text) {
                            Some(chosen) => {
                                self.chose(chosen);
                                true
                            }
                            None => false,
                        },
                        Role::Key => self.key(&text),
                    };
                }
                Frame::Map {
                    fields,
                    written,
                    last,
                    next,
                } => match (*next, b) {
                    (MapNext::KeyOrEnd | MapNext::Key, b'"') => {
                        // Only if a field may still come.
                        if !(0..fields.len()).any(|i| fields.may_come(i, *written, *last)) {
                            return false;
                        }
                        self.stack.push(Frame::Text {
                            role: Role::Key,
                            text: Vec::new(),
                            length: 0,
                            escape: Escape::None,
                        });
                        return true;
                    }
                    (MapNext::KeyOrEnd | MapNext::CommaOrEnd, b'}') => {
                        let missing = (0..fields.len())
                            .any(|i| fields.required(i) && *written & (1 << i) == 0);
                        if missing {
                            return false;
                        }
                        self.stack.pop();
                        return true;
                    }
                    (MapNext::Colon(i), b':') => {
                        *next = MapNext::CommaOrEnd;
                        let Some(schema) = fields.schema(i) else {
                            return false;
                        };
                        self.stack.push(Frame::Value(schema));
                        return true;
                    }
                    (MapNext::CommaOrEnd, b',') => {
                        // Only if a field may still come.
                        if !(0..fields.len()).any(|i| fields.may_come(i, *written, *last)) {
                            return false;
                        }
                        *next = MapNext::Key;
                        return true;
                    }
                    _ => return false,
                },
                Frame::List { item, next } => match (*next, b) {
                    (ListNext::ItemOrEnd | ListNext::CommaOrEnd, b']') => {
                        self.stack.pop();
                        return true;
                    }
                    (ListNext::CommaOrEnd, b',') => {
                        *next = ListNext::Item;
                        return true;
                    }
                    (ListNext::ItemOrEnd | ListNext::Item, _) => {
                        *next = ListNext::CommaOrEnd;
                        let item = *item;
                        self.stack.push(Frame::Value(item));
                        // The item's first byte: read again by its frame.
                    }
                    _ => return false,
                },
            }
        }
    }

    /// Whether `prefix` begins the name of a field that may come next in
    /// the open object.
    fn key_could_be(&self, prefix: &str) -> bool {
        let Some(Frame::Map {
            fields,
            written,
            last,
            ..
        }) = self.stack.iter().rev().nth(1)
        else {
            return false;
        };
        (0..fields.len())
            .any(|i| fields.may_come(i, *written, *last) && fields.name(i).starts_with(prefix))
    }

    /// The key `name` closed: the open object's field, written now.
    fn key(&mut self, name: &str) -> bool {
        let Some(Frame::Map {
            fields,
            written,
            last,
            next,
        }) = self.stack.last_mut()
        else {
            return false;
        };
        match (0..fields.len()).find(|&i| fields.name(i) == name) {
            Some(i) if fields.may_come(i, *written, *last) => {
                *written |= 1 << i;
                *last = Some(i);
                *next = MapNext::Colon(i);
                true
            }
            _ => false,
        }
    }

    /// A choice closed: if it's a call's name, that tool's parameters come.
    fn chose(&mut self, chosen: usize) {
        if let Some(Frame::Map {
            fields: Fields::Call { chosen: tool, .. },
            last: Some(0),
            ..
        }) = self.stack.last_mut()
        {
            *tool = Some(chosen);
        }
    }

    /// Whether `token` can come next, as [`Matcher::mask`] judges each:
    /// so the first of the likeliest it allows is what masking all of
    /// them, then taking the likeliest, gives.
    pub fn allows_token(&self, token: u32, vocabulary: &Vocabulary) -> bool {
        if self.is_complete() {
            return token == vocabulary.end;
        }
        let Some((&first, rest)) = vocabulary
            .pieces
            .get(token as usize)
            .and_then(|piece| piece.split_first())
        else {
            return false;
        };
        let mut after = self.clone();
        after.take(first) && after.allows(rest)
    }

    /// Takes out of `logits` every token that can't come next: those whose
    /// bytes the matcher refuses, those with none (control tokens), and
    /// `vocabulary`'s end, until the value is whole, when the end is all
    /// that's left.
    pub fn mask(&self, logits: &mut [f32], vocabulary: &Vocabulary) {
        if self.is_complete() {
            for (token, logit) in logits.iter_mut().enumerate() {
                if token as u32 != vocabulary.end {
                    *logit = f32::NEG_INFINITY;
                }
            }
            return;
        }
        let mut allowed = vec![false; logits.len()];
        for (first, tokens) in vocabulary.by_first.iter().enumerate() {
            if tokens.is_empty() {
                continue;
            }
            let mut after = self.clone();
            if !after.take(first as u8) {
                continue;
            }
            for &token in tokens {
                let piece = &vocabulary.pieces[token as usize];
                if after.allows(&piece[1..]) {
                    allowed[token as usize] = true;
                }
            }
        }
        for (logit, allowed) in logits.iter_mut().zip(allowed) {
            if !allowed {
                *logit = f32::NEG_INFINITY;
            }
        }
    }
}

/// Whether a number whose digits so far read `n` can still end in
/// `min..=max`: as written, or with more digits, each of which takes it ten
/// times further from zero.
/// Whether a number written so far, `text`, can still end in
/// `min..=max`: past the largest, or below the least, more digits only
/// take it further away, and a leading zero takes none.
fn could_end(text: &[u8], min: i64, max: i64) -> bool {
    let Some(n) = std::str::from_utf8(text)
        .ok()
        .and_then(|t| t.parse::<i64>().ok())
    else {
        return false;
    };
    let digits: Vec<&u8> = text.iter().filter(|d| d.is_ascii_digit()).collect();
    if digits == [&b'0'] {
        return (min..=max).contains(&0);
    }
    could_reach(n, min, max)
}

fn could_reach(n: i64, min: i64, max: i64) -> bool {
    let (mut low, mut high) = (n as i128, n as i128);
    for _ in 0..DIGITS {
        if low <= max as i128 && high >= min as i128 {
            return true;
        }
        if n >= 0 {
            (low, high) = (low * 10, high * 10 + 9);
        } else {
            (low, high) = (low * 10 - 9, high * 10);
        }
        if low > max as i128 || high < min as i128 {
            return false;
        }
    }
    false
}

/// A model's tokens as the bytes each writes, grouped by its first byte,
/// so a matcher tries each first byte once.
pub struct Vocabulary {
    pieces: Vec<Vec<u8>>,
    by_first: Vec<Vec<u32>>,
    /// The token that ends the text.
    end: u32,
}

impl Vocabulary {
    /// The vocabulary of `pieces`, each token's bytes, or none for a
    /// control token, which never comes in a value; `end` ends the text.
    pub fn new(pieces: Vec<Option<Vec<u8>>>, end: u32) -> Vocabulary {
        let mut by_first = vec![Vec::new(); 256];
        let pieces: Vec<Vec<u8>> = pieces
            .into_iter()
            .enumerate()
            .map(|(token, piece)| {
                let piece = piece.unwrap_or_default();
                if let Some(&first) = piece.first() {
                    by_first[first as usize].push(token as u32);
                }
                piece
            })
            .collect();
        Vocabulary {
            pieces,
            by_first,
            end,
        }
    }

    /// The bytes `token` writes.
    pub fn piece(&self, token: u32) -> &[u8] {
        &self.pieces[token as usize]
    }
}

/// Walks `schema`'s tagged calls at random, `walks` times from `seed`,
/// each byte one the matcher allows, and gives the text of the first walk
/// that reached a state where no byte may come and the call isn't whole:
/// a dead end, where a model could only give up.
pub fn dead_end(schema: &Schema, walks: usize, seed: u64) -> Option<String> {
    let mut state = seed | 1;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let alphabet: Vec<u8> = (0x20..0x7f).chain([b'\n']).collect();
    let tags: &[u8] = b"<>/\n=";
    for _ in 0..walks {
        let mut m = Matcher::tagged(schema);
        let mut text = Vec::new();
        for _ in 0..400 {
            if m.is_complete() {
                break;
            }
            let allowed: Vec<u8> = alphabet
                .iter()
                .copied()
                .filter(|&b| m.allows(&[b]))
                .collect();
            if allowed.is_empty() {
                return Some(String::from_utf8_lossy(&text).into_owned());
            }
            // Lean toward the tags' bytes, so walks reach a call's end.
            let leaning: Vec<u8> = allowed
                .iter()
                .copied()
                .filter(|b| tags.contains(b))
                .collect();
            let from = if !leaning.is_empty() && next() % 3 == 0 {
                &leaning
            } else {
                &allowed
            };
            let b = from[(next() % from.len() as u64) as usize];
            assert!(m.accept(&[b]));
            text.push(b);
        }
    }
    None
}
