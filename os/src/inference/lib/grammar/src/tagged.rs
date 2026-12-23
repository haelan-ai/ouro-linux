// SPDX-License-Identifier: MPL-2.0

//! A tool call written in tags, as Qwen 4 writes one, read into the JSON
//! a [`Matcher`] holds to its schema: `<function=get>\n<parameter=address>\n
//! network/x\n</parameter>\n</function>` reads as `{"name":"get",
//! "arguments":{"address":"network/x"}}`. A parameter whose value is text
//! is written as it is, up to `\n</parameter>\n`; any other as JSON.

use crate::Matcher;

const OPEN: &[u8] = b"<function=";
const PARAMETER: &[u8] = b"<parameter=";
const CLOSE: &[u8] = b"</function>";
const END: &[u8] = b"\n</parameter>\n";

/// Whether the value being written could end here: text with its
/// closing quote, anything else as whole, so what follows it may come.
fn closes(matcher: &Matcher, text: bool) -> bool {
    if text {
        matcher.allows_json(b"\"", false)
    } else {
        matcher.allows_json(b",", false) || matcher.allows_json(b"}", false)
    }
}

/// Where reading the tags has got to.
#[derive(Clone)]
pub struct Tagged {
    state: State,
    /// Bytes read toward a tag not yet whole.
    pending: Vec<u8>,
    /// Whether a parameter has been written.
    any: bool,
    /// The parameters' key in the JSON.
    key: &'static str,
    /// The JSON read so far.
    json: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Open,
    Name,
    /// The line break after `>`, then what comes next.
    Break(After),
    Next,
    Parameter,
    /// A value, text or JSON.
    Value {
        text: bool,
    },
    Done,
}

#[derive(Clone, Copy, PartialEq)]
enum After {
    Name,
    Parameter,
}

impl Tagged {
    pub fn new(key: &'static str) -> Tagged {
        Tagged {
            state: State::Open,
            pending: Vec::new(),
            any: false,
            key,
            json: Vec::new(),
        }
    }

    pub fn is_done(&self) -> bool {
        self.state == State::Done
    }

    pub fn json(&self) -> &[u8] {
        &self.json
    }

    /// Takes one byte as written, giving `matcher` the JSON it reads as;
    /// or says it can't come next.
    pub fn take(&mut self, b: u8, matcher: &mut Matcher) -> bool {
        match self.state {
            State::Open => match self.toward(b, &[OPEN]) {
                Some(Some(_)) => self.emit(matcher, b"{\"name\":\"", State::Name),
                Some(None) => true,
                None => false,
            },
            State::Name | State::Parameter if b == b'>' => {
                let (json, after) = if self.state == State::Name {
                    (format!("\",\"{}\":{{", self.key), After::Name)
                } else {
                    ("\":".to_owned(), After::Parameter)
                };
                self.emit(matcher, json.as_bytes(), State::Break(after))
            }
            // A name's letters: nothing JSON would have to escape.
            State::Name | State::Parameter => {
                !matches!(b, b'"' | b'\\' | 0..=0x1f) && self.emit(matcher, &[b], self.state)
            }
            State::Break(after) => {
                if b != b'\n' {
                    return false;
                }
                self.state = match after {
                    After::Name => State::Next,
                    After::Parameter => {
                        let text = matcher.wants_text();
                        if text && !self.feed(matcher, b"\"") {
                            return false;
                        }
                        State::Value { text }
                    }
                };
                true
            }
            // Only a tag that can be finished may be begun: no parameter
            // when none may come, and no close while a required one is
            // missing. Otherwise its first bytes would be taken, and then
            // nothing could follow them.
            State::Next => {
                let parameter: &[u8] = if self.any { b",\"" } else { b"\"" };
                let open = matcher.allows_json(parameter, true);
                let close = matcher.allows_json(b"}}", false);
                let tags: Vec<&[u8]> = [(PARAMETER, open), (CLOSE, close)]
                    .into_iter()
                    .filter_map(|(tag, may)| may.then_some(tag))
                    .collect();
                match self.toward(b, &tags) {
                    Some(Some(i)) if tags[i] == PARAMETER => {
                        self.any = true;
                        self.emit(matcher, parameter, State::Parameter)
                    }
                    Some(Some(_)) => self.emit(matcher, b"}}", State::Done),
                    Some(None) => true,
                    None => false,
                }
            }
            State::Value { text } => {
                let mut held = std::mem::take(&mut self.pending);
                held.push(b);
                // The end may begin only where the value could end: else
                // its first byte is the value's, or nothing.
                if END.starts_with(&held) && (held.len() > 1 || closes(matcher, text)) {
                    if held.len() < END.len() {
                        self.pending = held;
                        return true;
                    }
                    let close: &[u8] = if text { b"\"" } else { b"" };
                    return self.emit(matcher, close, State::Next);
                }
                // Not the end after all: what was held is the value's, and
                // this byte starts again.
                held.pop();
                for &h in &held {
                    if !self.content(matcher, h, text) {
                        return false;
                    }
                }
                if b == END[0] && closes(matcher, text) {
                    self.pending = vec![b];
                    true
                } else {
                    self.content(matcher, b, text)
                }
            }
            State::Done => false,
        }
    }

    /// `b` toward one of `tags`: the one it completes, none yet, or no
    /// tag at all.
    fn toward(&mut self, b: u8, tags: &[&[u8]]) -> Option<Option<usize>> {
        self.pending.push(b);
        if let Some(i) = tags.iter().position(|t| *t == self.pending.as_slice()) {
            self.pending.clear();
            return Some(Some(i));
        }
        tags.iter()
            .any(|t| t.starts_with(&self.pending))
            .then_some(None)
    }

    /// A byte of a value: text escaped as JSON writes it, else as it is.
    fn content(&mut self, matcher: &mut Matcher, b: u8, text: bool) -> bool {
        if !text {
            return self.feed(matcher, &[b]);
        }
        let escaped: Vec<u8> = match b {
            b'"' => b"\\\"".to_vec(),
            b'\\' => b"\\\\".to_vec(),
            b'\n' => b"\\n".to_vec(),
            b'\r' => b"\\r".to_vec(),
            b'\t' => b"\\t".to_vec(),
            0..=0x1f => format!("\\u{b:04x}").into_bytes(),
            _ => vec![b],
        };
        self.feed(matcher, &escaped)
    }

    fn emit(&mut self, matcher: &mut Matcher, json: &[u8], then: State) -> bool {
        if !self.feed(matcher, json) {
            return false;
        }
        self.state = then;
        true
    }

    fn feed(&mut self, matcher: &mut Matcher, json: &[u8]) -> bool {
        self.json.extend_from_slice(json);
        json.iter().all(|&j| matcher.byte(j))
    }
}
