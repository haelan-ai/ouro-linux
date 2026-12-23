// SPDX-License-Identifier: MPL-2.0

//! Offloading a model to an accelerator: the inference plugin's protocol
//! with the GPU helper, which runs from the CUDA extension as its own user.
//! It's narrow on purpose: one connection holds one model, its weights
//! once, and the sequences it keeps on them, numbered from 0, each a
//! conversation's keys, values and state; a `Load` names where its file is
//! on the models partition, or its files, the parts of a split model, in
//! order, then each `Forward` runs one token at one position of one
//! sequence and answers the next token's logits, and a `Step` one token
//! for each of several. A position behind a sequence's end takes it back
//! there; 0 starts it afresh. Nothing else can be asked: no paths but the
//! partition the helper is given, no programs, no memory to read. A `Load`
//! answers `Loaded`; a `Forward`, the logits (f32s), or, asked for its
//! `top` likeliest, those and what the whole vocabulary's softmax needs
//! (`Top`); a `Step`, a `Top` each (`steps`); `Logits`, a sequence's last
//! logits whole, run no more, for when the top weren't enough.
//!
//! Every message is a length (u32, little-endian), then the message: a
//! request is its kind (u8) and fields; an answer is 0 and the payload, or
//! 1 and why it failed, as text.

#[cfg(test)]
mod tests;

use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::Path,
};

/// Where the GPU helper serves.
pub const SOCKET: &str = "/run/node/run/gpu/gpu.sock";

/// The largest message: a vocabulary's logits, with room.
const LARGEST: u32 = 64 << 20;

/// A request to the helper.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Load the model whose files are `parts`, each `(offset, length)` on
    /// the models partition, in order (one, unless the model is split),
    /// keeping `sequences` sequences on its one copy of the weights, each
    /// its own keys, values and state for `context` tokens. Zero asks
    /// the helper to size the context on the device. Any other value
    /// requests exactly that many positions per sequence.
    Load {
        parts: Vec<(u64, u64)>,
        context: u32,
        sequences: u32,
    },
    /// As `Load`, its files each read through dm-verity, as the volume
    /// plugin maps them (`storage.Map.v1.action`): each `(minor, length)`, the
    /// device `/dev/dm-<minor>` from its start, which the helper may read
    /// only if it was given it; every block is checked as it's read.
    LoadMapped {
        parts: Vec<(u32, u64)>,
        context: u32,
        sequences: u32,
    },
    /// Run `token` at `position` of `sequence`, and answer the logits, or
    /// with `top` above 0 only the `top` likeliest, as `Top` (at
    /// `temperature`).
    Forward {
        sequence: u32,
        token: u32,
        position: u32,
        top: u32,
        temperature: f32,
    },
    /// Answer `sequence`'s last logits whole.
    Logits { sequence: u32 },
    /// Run `tokens` at positions from `start` of `sequence`, as a
    /// `Forward` each in turn would, every one's keys and values kept, and
    /// answer as a `Forward` for the last: its logits, or its `top`
    /// likeliest (at `temperature`).
    Prefill {
        sequence: u32,
        start: u32,
        top: u32,
        temperature: f32,
        tokens: Vec<u32>,
    },
    /// A token for each of several sequences, as a `Forward` each would,
    /// in one call, and a `Top` each, in order.
    Step { tokens: Vec<Entry> },
    /// Keep `count` sequences on the model loaded, as many as fit when
    /// more: one added starts empty, and the highest-numbered go when
    /// fewer. Answers `Loaded`.
    Sequences { count: u32 },
    /// Save just the current, fully consumed opening, if all its IDs
    /// match and there is spare memory. One byte answers 1 on success.
    Capture { sequence: u32, tokens: Vec<u32> },
    /// Restore into this seat only when all IDs and length match.
    Restore { sequence: u32, tokens: Vec<u32> },
}

/// One sequence's token in a `Step`: a `Forward`'s fields, its `top` at
/// least 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entry {
    pub sequence: u32,
    pub token: u32,
    pub position: u32,
    pub top: u32,
    pub temperature: f32,
}

/// What a `Load` answers: the model's vocabulary and the context each
/// sequence keeps; the sequences kept, perhaps fewer than asked for, if
/// no more fit; the most tokens a `Prefill` runs through the layers
/// together, so a prompt sent in pieces of it lets other sequences' steps
/// go between; and the GPU's bytes a sequence takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loaded {
    pub vocabulary: u32,
    pub context: u32,
    pub sequences: u32,
    pub batch: u32,
    pub bytes_per_sequence: u64,
}

impl Loaded {
    /// Match the response to the request before opening a seat. A single
    /// automatic position cannot hold even one input and its continuation.
    fn check_context(&self, request: u32) -> Result<(), String> {
        if request == 0 && self.context <= 1 {
            return Err("the GPU returned no usable automatic context. Check that the CUDA extension supports automatic sizing".into());
        }
        if request != 0 && self.context != request {
            return Err(format!(
                "the GPU returned {} tokens for a requested context of {request}",
                self.context
            ));
        }
        Ok(())
    }

    pub fn encode(&self) -> Vec<u8> {
        [
            &self.vocabulary.to_le_bytes()[..],
            &self.context.to_le_bytes(),
            &self.sequences.to_le_bytes(),
            &self.batch.to_le_bytes(),
            &self.bytes_per_sequence.to_le_bytes(),
        ]
        .concat()
    }

    pub fn decode(bytes: &[u8]) -> Option<Loaded> {
        if bytes.len() != 24 {
            return None;
        }
        let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
        Some(Loaded {
            vocabulary: u32_at(0),
            context: u32_at(4),
            sequences: u32_at(8),
            batch: u32_at(12),
            bytes_per_sequence: u64::from_le_bytes(bytes[16..24].try_into().expect("8 bytes")),
        })
    }
}

impl Request {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            Request::Load {
                parts,
                context,
                sequences,
            } => {
                out.push(1);
                out.extend(context.to_le_bytes());
                out.extend(sequences.to_le_bytes());
                out.extend((parts.len() as u32).to_le_bytes());
                for (offset, length) in parts {
                    out.extend(offset.to_le_bytes());
                    out.extend(length.to_le_bytes());
                }
            }
            Request::LoadMapped {
                parts,
                context,
                sequences,
            } => {
                out.push(7);
                out.extend(context.to_le_bytes());
                out.extend(sequences.to_le_bytes());
                out.extend((parts.len() as u32).to_le_bytes());
                for (minor, length) in parts {
                    out.extend(minor.to_le_bytes());
                    out.extend(length.to_le_bytes());
                }
            }
            Request::Forward {
                sequence,
                token,
                position,
                top,
                temperature,
            } => {
                out.push(2);
                out.extend(sequence.to_le_bytes());
                out.extend(token.to_le_bytes());
                out.extend(position.to_le_bytes());
                out.extend(top.to_le_bytes());
                out.extend(temperature.to_le_bytes());
            }
            Request::Logits { sequence } => {
                out.push(3);
                out.extend(sequence.to_le_bytes());
            }
            Request::Prefill {
                sequence,
                start,
                top,
                temperature,
                tokens,
            } => {
                out.push(4);
                out.extend(sequence.to_le_bytes());
                out.extend(start.to_le_bytes());
                out.extend(top.to_le_bytes());
                out.extend(temperature.to_le_bytes());
                out.extend((tokens.len() as u32).to_le_bytes());
                for token in tokens {
                    out.extend(token.to_le_bytes());
                }
            }
            Request::Sequences { count } => {
                out.push(6);
                out.extend(count.to_le_bytes());
            }
            Request::Capture { sequence, tokens } | Request::Restore { sequence, tokens } => {
                out.push(if matches!(self, Request::Capture { .. }) {
                    8
                } else {
                    9
                });
                out.extend(sequence.to_le_bytes());
                out.extend((tokens.len() as u32).to_le_bytes());
                for token in tokens {
                    out.extend(token.to_le_bytes());
                }
            }
            Request::Step { tokens } => {
                out.push(5);
                out.extend((tokens.len() as u32).to_le_bytes());
                for entry in tokens {
                    out.extend(entry.sequence.to_le_bytes());
                    out.extend(entry.token.to_le_bytes());
                    out.extend(entry.position.to_le_bytes());
                    out.extend(entry.top.to_le_bytes());
                    out.extend(entry.temperature.to_le_bytes());
                }
            }
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Request> {
        let u32_at = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        let u64_at = |at: usize| Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?));
        match (bytes.first()?, bytes.len()) {
            (1, len) if len >= 13 => {
                let n = u32_at(9)? as usize;
                if len != 13 + 16 * n {
                    return None;
                }
                Some(Request::Load {
                    context: u32_at(1)?,
                    sequences: u32_at(5)?,
                    parts: (0..n)
                        .map(|i| Some((u64_at(13 + 16 * i)?, u64_at(21 + 16 * i)?)))
                        .collect::<Option<_>>()?,
                })
            }
            (7, len) if len >= 13 => {
                let n = u32_at(9)? as usize;
                if len != 13 + 12 * n {
                    return None;
                }
                Some(Request::LoadMapped {
                    context: u32_at(1)?,
                    sequences: u32_at(5)?,
                    parts: (0..n)
                        .map(|i| Some((u32_at(13 + 12 * i)?, u64_at(17 + 12 * i)?)))
                        .collect::<Option<_>>()?,
                })
            }
            (2, 21) => Some(Request::Forward {
                sequence: u32_at(1)?,
                token: u32_at(5)?,
                position: u32_at(9)?,
                top: u32_at(13)?,
                temperature: f32::from_bits(u32_at(17)?),
            }),
            (3, 5) => Some(Request::Logits {
                sequence: u32_at(1)?,
            }),
            (4, len) if len >= 21 => {
                let n = u32_at(17)? as usize;
                if len != 21 + 4 * n {
                    return None;
                }
                Some(Request::Prefill {
                    sequence: u32_at(1)?,
                    start: u32_at(5)?,
                    top: u32_at(9)?,
                    temperature: f32::from_bits(u32_at(13)?),
                    tokens: (0..n).map(|i| u32_at(21 + 4 * i)).collect::<Option<_>>()?,
                })
            }
            (6, 5) => Some(Request::Sequences { count: u32_at(1)? }),
            (kind @ (8 | 9), len) if len >= 13 => {
                let sequence = u32_at(1)?;
                let n = u32_at(5)? as usize;
                if n.checked_mul(4)?.checked_add(9)? != len {
                    return None;
                }
                let tokens = (0..n).map(|i| u32_at(9 + 4 * i)).collect::<Option<_>>()?;
                Some(if *kind == 8 {
                    Request::Capture { sequence, tokens }
                } else {
                    Request::Restore { sequence, tokens }
                })
            }
            (5, len) if len >= 5 => {
                let n = u32_at(1)? as usize;
                if len != 5 + 20 * n {
                    return None;
                }
                Some(Request::Step {
                    tokens: (0..n)
                        .map(|i| {
                            let at = 5 + 20 * i;
                            Some(Entry {
                                sequence: u32_at(at)?,
                                token: u32_at(at + 4)?,
                                position: u32_at(at + 8)?,
                                top: u32_at(at + 12)?,
                                temperature: f32::from_bits(u32_at(at + 16)?),
                            })
                        })
                        .collect::<Option<_>>()?,
                })
            }
            _ => None,
        }
    }
}

/// A `Step`'s answers, one `Top` each, in order: the count (u32), then
/// each's length (u32) and bytes.
pub fn steps(tops: &[Top]) -> Vec<u8> {
    let mut out = (tops.len() as u32).to_le_bytes().to_vec();
    for top in tops {
        let bytes = top.encode();
        out.extend((bytes.len() as u32).to_le_bytes());
        out.extend(bytes);
    }
    out
}

/// A `Step`'s answers read back.
pub fn read_steps(bytes: &[u8]) -> Option<Vec<Top>> {
    let u32_at = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let n = u32_at(0)? as usize;
    let mut at = 4;
    let mut tops = Vec::with_capacity(n.min(1024));
    for _ in 0..n {
        let len = u32_at(at)? as usize;
        tops.push(Top::decode(bytes.get(at + 4..at + 4 + len)?)?);
        at += 4 + len;
    }
    (at == bytes.len()).then_some(tops)
}

/// The likeliest tokens and the softmax's terms, the sampler's own.
pub use transformer::{Top, select};

/// Writes one message.
pub fn send(stream: &mut impl Write, message: &[u8]) -> io::Result<()> {
    let length =
        u32::try_from(message.len()).map_err(|_| io::Error::other("a message too long"))?;
    stream.write_all(&length.to_le_bytes())?;
    stream.write_all(message)?;
    stream.flush()
}

/// Reads one message, or `None` at the end of the stream.
pub fn receive(stream: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut length = [0; 4];
    match stream.read_exact(&mut length) {
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        other => other?,
    }
    let length = u32::from_le_bytes(length);
    if length > LARGEST {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a message too long",
        ));
    }
    let mut message = vec![0; length as usize];
    stream.read_exact(&mut message)?;
    Ok(Some(message))
}

/// An answer: the payload, or why the request failed.
pub fn answer(result: &Result<Vec<u8>, String>) -> Vec<u8> {
    match result {
        Ok(payload) => [&[0u8][..], payload].concat(),
        Err(why) => [&[1u8][..], why.as_bytes()].concat(),
    }
}

/// An answer read back.
fn answered(message: Vec<u8>) -> Result<Vec<u8>, String> {
    match message.split_first() {
        Some((0, payload)) => Ok(payload.to_vec()),
        Some((1, why)) => Err(String::from_utf8_lossy(why).into_owned()),
        _ => Err("the GPU helper's answer is malformed".to_owned()),
    }
}

/// A model on the GPU, through the helper: the connection holds it, and
/// its sequences, each a conversation's keys, values and state.
pub struct Offloaded {
    stream: UnixStream,
    /// How many logits each token gives.
    pub vocabulary: usize,
    /// The number of tokens actually reserved for each sequence.
    pub context: usize,
    /// The sequences the helper keeps, numbered from 0.
    pub sequences: usize,
    /// The most tokens a `prefill` runs through the layers together.
    pub batch: usize,
    /// The GPU's bytes a sequence takes.
    pub bytes_per_sequence: u64,
}

impl Offloaded {
    /// Has the helper at `socket` load the model in `parts`, each
    /// `(offset, length)` on the models partition, in order (one, unless
    /// the model is split), keeping `sequences` sequences of `context`
    /// tokens each, or as many as fit.
    pub fn load(
        socket: &Path,
        parts: &[(u64, u64)],
        context: u32,
        sequences: u32,
    ) -> Result<Offloaded, String> {
        Offloaded::asking(
            socket,
            &Request::Load {
                parts: parts.to_vec(),
                context,
                sequences,
            },
        )
    }

    /// As `load`, the model's files each read through dm-verity:
    /// `(minor, length)` each, the device `/dev/dm-<minor>` from its start.
    pub fn load_mapped(
        socket: &Path,
        parts: &[(u32, u64)],
        context: u32,
        sequences: u32,
    ) -> Result<Offloaded, String> {
        Offloaded::asking(
            socket,
            &Request::LoadMapped {
                parts: parts.to_vec(),
                context,
                sequences,
            },
        )
    }

    fn asking(socket: &Path, request: &Request) -> Result<Offloaded, String> {
        let mut stream =
            UnixStream::connect(socket).map_err(|err| format!("reaching the GPU helper: {err}"))?;
        let loaded = Loaded::decode(&call(&mut stream, request)?)
            .ok_or("the GPU helper's answer is malformed")?;
        if let Request::Load { context, .. } | Request::LoadMapped { context, .. } = request {
            loaded.check_context(*context)?;
        }
        Ok(Offloaded {
            vocabulary: loaded.vocabulary as usize,
            context: loaded.context as usize,
            sequences: loaded.sequences as usize,
            batch: loaded.batch as usize,
            bytes_per_sequence: loaded.bytes_per_sequence,
            stream,
        })
    }

    /// Runs `token` at `position` of `sequence`, and gives the next
    /// token's logits.
    pub fn forward(
        &mut self,
        sequence: u32,
        token: u32,
        position: u32,
    ) -> Result<Vec<f32>, String> {
        let request = Request::Forward {
            sequence,
            token,
            position,
            top: 0,
            temperature: 0.0,
        };
        let payload = call(&mut self.stream, &request)?;
        self.floats(payload)
    }

    /// Runs `token` at `position` of `sequence`, and gives the next
    /// token's `top` likeliest, with the softmax's terms at `temperature`.
    pub fn top(
        &mut self,
        sequence: u32,
        token: u32,
        position: u32,
        top: u32,
        temperature: f32,
    ) -> Result<Top, String> {
        let request = Request::Forward {
            sequence,
            token,
            position,
            top,
            temperature,
        };
        let payload = call(&mut self.stream, &request)?;
        Top::decode(&payload).ok_or_else(|| "the GPU helper's answer is malformed".to_owned())
    }

    /// Runs `tokens` at positions from `start` of `sequence` in one call,
    /// as `top` would each in turn, and gives the last one's `top`
    /// likeliest.
    pub fn prefill(
        &mut self,
        sequence: u32,
        tokens: &[u32],
        start: u32,
        top: u32,
        temperature: f32,
    ) -> Result<Top, String> {
        let request = Request::Prefill {
            sequence,
            start,
            top: top.max(1),
            temperature,
            tokens: tokens.to_vec(),
        };
        let payload = call(&mut self.stream, &request)?;
        Top::decode(&payload).ok_or_else(|| "the GPU helper's answer is malformed".to_owned())
    }

    /// Confirm the exact sequence in the helper, even on a cache hit.
    pub fn capture_prefix(&mut self, sequence: u32, tokens: &[u32]) -> Result<bool, String> {
        self.confirm(Request::Capture {
            sequence,
            tokens: tokens.to_vec(),
        })
    }

    pub fn restore_prefix(&mut self, sequence: u32, tokens: &[u32]) -> Result<bool, String> {
        self.confirm(Request::Restore {
            sequence,
            tokens: tokens.to_vec(),
        })
    }

    fn confirm(&mut self, request: Request) -> Result<bool, String> {
        match call(&mut self.stream, &request)?.as_slice() {
            [0] => Ok(false),
            [1] => Ok(true),
            _ => Err("the GPU helper's prefix acknowledgement is malformed".into()),
        }
    }

    /// A token for each of several sequences in one call, and each one's
    /// `top` likeliest, in order.
    pub fn step(&mut self, tokens: &[Entry]) -> Result<Vec<Top>, String> {
        let request = Request::Step {
            tokens: tokens.to_vec(),
        };
        let payload = call(&mut self.stream, &request)?;
        read_steps(&payload)
            .filter(|tops| tops.len() == tokens.len())
            .ok_or_else(|| "the GPU helper's answer is malformed".to_owned())
    }

    /// Keeps `count` sequences, as many as fit when more, and says how many
    /// it keeps: one added starts empty, and the highest-numbered go when
    /// fewer.
    pub fn sequences(&mut self, count: u32) -> Result<usize, String> {
        let loaded = Loaded::decode(&call(&mut self.stream, &Request::Sequences { count })?)
            .ok_or("the GPU helper's answer is malformed")?;
        self.sequences = loaded.sequences as usize;
        Ok(self.sequences)
    }

    /// `sequence`'s last logits whole, when its top weren't enough.
    pub fn logits(&mut self, sequence: u32) -> Result<Vec<f32>, String> {
        let payload = call(&mut self.stream, &Request::Logits { sequence })?;
        self.floats(payload)
    }

    fn floats(&self, payload: Vec<u8>) -> Result<Vec<f32>, String> {
        if payload.len() != 4 * self.vocabulary {
            return Err("the GPU helper gave the wrong number of logits".to_owned());
        }
        Ok(payload
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect())
    }
}

fn call(stream: &mut UnixStream, request: &Request) -> Result<Vec<u8>, String> {
    let failed = |err: io::Error| format!("the GPU helper: {err}");
    send(stream, &request.encode()).map_err(failed)?;
    let message = receive(stream)
        .map_err(failed)?
        .ok_or("the GPU helper hung up")?;
    answered(message)
}
