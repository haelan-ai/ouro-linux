// SPDX-License-Identifier: MPL-2.0

//! Multicast DNS (RFC 6762) and DNS-based service discovery (RFC 6763):
//! the DNS messages a node sends and reads to answer for its own name and
//! services on a network segment, and to find others'. No sockets here, so
//! it's tested on the host.
//!
//! mDNS is ordinary DNS (RFC 1035) sent to the group 224.0.0.251, port
//! 5353, where every host on the segment listens and answers for its own
//! names under `.local`. A message is a 12-byte header (an ID, flags, and
//! how many questions and records follow), then the questions, then the
//! answer, authority and additional records. Names are labels, each a
//! length byte and its bytes, ended by a zero; a label's length with its
//! top two bits set is instead a pointer to a name earlier in the message.
//! Numbers are big-endian. mDNS borrows each question's and record's top
//! class bit: in a question, "answer me directly"; in a record, "this is
//! the whole set of its name and type, flush what you cached".
//!
//! DNS-SD names a service three ways: a pointer from its type, such as
//! `_node._tcp.local`, to each instance, such as `node-1._node._tcp.local`;
//! the instance's SRV record, naming its host and port; and its TXT
//! record, short `key=value` texts. The host's A records give its
//! addresses.
//!
//! Names are written as text, labels joined by dots; a dot or backslash
//! inside a label is written with a backslash before it, as DNS's own
//! presentation format does.

use std::net::Ipv4Addr;

/// The port every host listens on, and the group it joins.
pub const PORT: u16 = 5353;
pub const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);

/// How long others may keep a record, as RFC 6762 recommends: two minutes
/// for those that name a host (A and SRV), 75 minutes for the rest.
pub const HOST_TTL: u32 = 120;
pub const OTHER_TTL: u32 = 4500;

/// The domain mDNS names are in.
pub const DOMAIN: &str = "local";

/// The Internet class, the only one used.
const IN: u16 = 1;
/// A question's "answer me directly" bit, and a record's "flush the rest".
const TOP: u16 = 0x8000;
/// The header's flags: a response, and an authoritative one, as every
/// mDNS response is.
const RESPONSE: u16 = 0x8000;
const AUTHORITATIVE: u16 = 0x0400;
const HEADER: usize = 12;
/// The longest label and name, from RFC 1035.
const LABEL: usize = 63;
const NAME: usize = 255;
/// How many pointers a name may follow before it's taken for a loop.
const JUMPS: usize = 32;

/// A record's type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    /// An IPv4 address.
    A,
    /// A pointer to another name: from a service type to an instance.
    Ptr,
    /// Short texts.
    Txt,
    /// A service's host and port.
    Srv,
    /// In a question: every type.
    Any,
    Other(u16),
}

impl Type {
    fn code(self) -> u16 {
        match self {
            Type::A => 1,
            Type::Ptr => 12,
            Type::Txt => 16,
            Type::Srv => 33,
            Type::Any => 255,
            Type::Other(code) => code,
        }
    }

    fn from_code(code: u16) -> Self {
        match code {
            1 => Type::A,
            12 => Type::Ptr,
            16 => Type::Txt,
            33 => Type::Srv,
            255 => Type::Any,
            code => Type::Other(code),
        }
    }
}

/// A question: a name, and the type of record wanted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub name: String,
    pub r#type: Type,
    /// Whether the asker wants the answer sent to it directly.
    pub unicast: bool,
}

/// What a record holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    A(Ipv4Addr),
    Ptr(String),
    Txt(Vec<String>),
    Srv {
        priority: u16,
        weight: u16,
        port: u16,
        target: String,
    },
    /// Any other type, as its bytes.
    Other(u16, Vec<u8>),
}

impl Data {
    pub fn r#type(&self) -> Type {
        match self {
            Data::A(_) => Type::A,
            Data::Ptr(_) => Type::Ptr,
            Data::Txt(_) => Type::Txt,
            Data::Srv { .. } => Type::Srv,
            Data::Other(code, _) => Type::from_code(*code),
        }
    }
}

/// A record: a name, how long it may be kept, and what it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub name: String,
    /// Seconds; zero says the record is gone.
    pub ttl: u32,
    /// Whether it is the whole set of its name and type.
    pub flush: bool,
    pub data: Data,
}

/// A message: a query, or a response.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    /// Zero in multicast messages, which RFC 6762 asks for.
    pub id: u16,
    pub response: bool,
    pub questions: Vec<Question>,
    pub answers: Vec<Record>,
    pub authority: Vec<Record>,
    pub additional: Vec<Record>,
}

impl Message {
    /// A query asking `questions`.
    pub fn query(questions: Vec<Question>) -> Self {
        Message {
            questions,
            ..Message::default()
        }
    }

    /// A response giving `answers`, with `additional` records that save the
    /// asker more questions.
    pub fn response(answers: Vec<Record>, additional: Vec<Record>) -> Self {
        Message {
            response: true,
            answers,
            additional,
            ..Message::default()
        }
    }

    /// The message in `bytes`, or why it isn't one.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < HEADER {
            return Err(format!("{} bytes is shorter than a header", bytes.len()));
        }
        let number = |at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
        let flags = number(2);
        let counts = [number(4), number(6), number(8), number(10)];
        let mut reader = Reader { bytes, at: HEADER };
        let mut message = Message {
            id: number(0),
            response: flags & RESPONSE != 0,
            ..Message::default()
        };
        for _ in 0..counts[0] {
            let name = reader.name()?;
            let r#type = Type::from_code(reader.u16()?);
            let class = reader.u16()?;
            message.questions.push(Question {
                name,
                r#type,
                unicast: class & TOP != 0,
            });
        }
        for (count, section) in [
            (counts[1], &mut message.answers),
            (counts[2], &mut message.authority),
            (counts[3], &mut message.additional),
        ] {
            for _ in 0..count {
                section.push(reader.record()?);
            }
        }
        Ok(message)
    }

    /// The message as bytes, or why a name in it can't be written.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let flags = if self.response {
            RESPONSE | AUTHORITATIVE
        } else {
            0
        };
        for number in [
            self.id,
            flags,
            self.questions.len() as u16,
            self.answers.len() as u16,
            self.authority.len() as u16,
            self.additional.len() as u16,
        ] {
            out.extend_from_slice(&number.to_be_bytes());
        }
        for question in &self.questions {
            put_name(&mut out, &question.name)?;
            out.extend_from_slice(&question.r#type.code().to_be_bytes());
            let class = IN | if question.unicast { TOP } else { 0 };
            out.extend_from_slice(&class.to_be_bytes());
        }
        for record in self
            .answers
            .iter()
            .chain(&self.authority)
            .chain(&self.additional)
        {
            put_record(&mut out, record)?;
        }
        Ok(out)
    }
}

/// Whether `a` and `b` are the same name: DNS compares names ignoring the
/// case of ASCII letters, with or without a final dot.
pub fn same(a: &str, b: &str) -> bool {
    a.trim_end_matches('.')
        .eq_ignore_ascii_case(b.trim_end_matches('.'))
}

/// The records among `own` that answer `question`: those of its name, and
/// of its type unless it asks for any.
pub fn answers<'a>(question: &Question, own: &'a [Record]) -> Vec<&'a Record> {
    own.iter()
        .filter(|record| same(&record.name, &question.name))
        .filter(|record| question.r#type == Type::Any || record.data.r#type() == question.r#type)
        .collect()
}

/// The record that says `name` has only the types of `records` (its own,
/// of that name), and no other: a negative answer (RFC 6762 §6.1), an
/// NSEC naming itself as the next name, with its types in one window's
/// bitmap. A querier asking for a type the name hasn't got, such as an
/// IPv6 address, knows at once rather than waiting.
pub fn nsec(name: &str, ttl: u32, records: &[&Record]) -> Result<Record, String> {
    let mut data = Vec::new();
    put_name(&mut data, name)?;
    let mut bitmap = [0u8; 32];
    let mut length = 0;
    for record in records {
        let code = record.data.r#type().code();
        if code < 256 {
            bitmap[usize::from(code / 8)] |= 0x80 >> (code % 8);
            length = length.max(usize::from(code / 8) + 1);
        }
    }
    data.push(0); // The window: types 0 to 255.
    data.push(length as u8);
    data.extend_from_slice(&bitmap[..length]);
    Ok(Record {
        name: name.to_owned(),
        ttl,
        flush: true,
        data: Data::Other(NSEC, data),
    })
}

/// The NSEC record's type.
pub const NSEC: u16 = 47;

/// A host's records: an A record for each of its addresses under `host`,
/// such as `node-1.local`, together the whole set.
pub fn host(host: &str, addresses: &[Ipv4Addr]) -> Vec<Record> {
    addresses
        .iter()
        .map(|address| Record {
            name: host.to_owned(),
            ttl: HOST_TTL,
            flush: true,
            data: Data::A(*address),
        })
        .collect()
}

/// A service instance, as DNS-SD names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Service {
    /// The instance's own label, such as `node-1`.
    pub instance: String,
    /// Its type, such as `_node._tcp`, under `.local`.
    pub r#type: String,
    /// The host it runs on, such as `node-1.local`.
    pub host: String,
    pub port: u16,
    /// Its TXT texts, each `key=value`.
    pub text: Vec<String>,
}

impl Service {
    /// The name every instance of the type is listed under: `<type>.local`.
    pub fn listing(r#type: &str) -> String {
        format!("{type}.{DOMAIN}", type = r#type)
    }

    /// The instance's full name: `<instance>.<type>.local`.
    pub fn name(&self) -> String {
        format!(
            "{}.{}",
            escape(&self.instance),
            Service::listing(&self.r#type)
        )
    }

    /// Its records: the type's pointer to it, its SRV and TXT records, and
    /// its host's A records for `addresses`.
    pub fn records(&self, addresses: &[Ipv4Addr]) -> Vec<Record> {
        let name = self.name();
        let mut records = vec![
            Record {
                name: Service::listing(&self.r#type),
                ttl: OTHER_TTL,
                // Others may list the same type: never the whole set.
                flush: false,
                data: Data::Ptr(name.clone()),
            },
            Record {
                name: name.clone(),
                ttl: HOST_TTL,
                flush: true,
                data: Data::Srv {
                    priority: 0,
                    weight: 0,
                    port: self.port,
                    target: self.host.clone(),
                },
            },
            Record {
                name,
                ttl: OTHER_TTL,
                flush: true,
                // A TXT record has at least one text, so none is one empty.
                data: Data::Txt(if self.text.is_empty() {
                    vec![String::new()]
                } else {
                    self.text.clone()
                }),
            },
        ];
        records.extend(host(&self.host, addresses));
        records
    }
}

/// An instance of a service type found in a response's records, with its
/// host's addresses where the response gave them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub service: Service,
    pub addresses: Vec<Ipv4Addr>,
    /// The shortest time to live among its records, in seconds: how long
    /// it may be kept. Zero says it's gone.
    pub ttl: u32,
}

/// Every instance of `r#type` that `records` name whole, with a pointer
/// from the type, and the instance's SRV record. Its TXT record and its
/// host's addresses are added where they're there too.
pub fn found(r#type: &str, records: &[Record]) -> Vec<Found> {
    let listing = Service::listing(r#type);
    records
        .iter()
        .filter(|record| same(&record.name, &listing))
        .filter_map(|pointer| {
            let Data::Ptr(name) = &pointer.data else {
                return None;
            };
            let (srv, host, port) = records.iter().find_map(|record| match &record.data {
                Data::Srv { port, target, .. } if same(&record.name, name) => {
                    Some((record, target.clone(), *port))
                }
                _ => None,
            })?;
            let instance = instance(name, &listing)?;
            let txt = records
                .iter()
                .find(|record| same(&record.name, name) && record.data.r#type() == Type::Txt);
            let text = match txt.map(|record| &record.data) {
                Some(Data::Txt(texts)) => texts.iter().filter(|t| !t.is_empty()).cloned().collect(),
                _ => Vec::new(),
            };
            let a: Vec<&Record> = records
                .iter()
                .filter(|record| same(&record.name, &host) && record.data.r#type() == Type::A)
                .collect();
            let ttl = [pointer.ttl, srv.ttl]
                .into_iter()
                .chain(txt.map(|record| record.ttl))
                .chain(a.iter().map(|record| record.ttl))
                .min()
                .unwrap_or(0);
            Some(Found {
                service: Service {
                    instance,
                    r#type: r#type.to_owned(),
                    host,
                    port,
                    text,
                },
                addresses: a
                    .iter()
                    .filter_map(|record| match record.data {
                        Data::A(address) => Some(address),
                        _ => None,
                    })
                    .collect(),
                ttl,
            })
        })
        .collect()
}

/// The instance's label in `name`, `<instance>.<listing>`.
fn instance(name: &str, listing: &str) -> Option<String> {
    let name = name.trim_end_matches('.');
    let cut = name.len().checked_sub(listing.len() + 1)?;
    let (label, rest) = name.split_at(cut);
    (rest.starts_with('.') && same(&rest[1..], listing)).then(|| unescape(label))
}

/// A label written as a name's text: a dot or backslash in it escaped.
pub fn escape(label: &str) -> String {
    label.replace('\\', "\\\\").replace('.', "\\.")
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.extend(chars.next()),
            c => out.push(c),
        }
    }
    out
}

/// The labels of a name's text, split at dots that aren't escaped.
fn labels(name: &str) -> Vec<String> {
    let mut labels = vec![String::new()];
    let mut chars = name.trim_end_matches('.').chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => labels.last_mut().expect("one").extend(chars.next()),
            '.' => labels.push(String::new()),
            c => labels.last_mut().expect("one").push(c),
        }
    }
    labels
}

fn put_name(out: &mut Vec<u8>, name: &str) -> Result<(), String> {
    let start = out.len();
    for label in labels(name) {
        if label.is_empty() || label.len() > LABEL {
            return Err(format!(
                "{name} has a label of {} bytes, not 1 to {LABEL}",
                label.len()
            ));
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    if out.len() - start > NAME {
        return Err(format!("{name} is longer than {NAME} bytes"));
    }
    Ok(())
}

fn put_record(out: &mut Vec<u8>, record: &Record) -> Result<(), String> {
    put_name(out, &record.name)?;
    out.extend_from_slice(&record.data.r#type().code().to_be_bytes());
    let class = IN | if record.flush { TOP } else { 0 };
    out.extend_from_slice(&class.to_be_bytes());
    out.extend_from_slice(&record.ttl.to_be_bytes());
    let mut data = Vec::new();
    match &record.data {
        Data::A(address) => data.extend_from_slice(&address.octets()),
        Data::Ptr(name) => put_name(&mut data, name)?,
        Data::Txt(texts) => {
            for text in texts {
                let len = u8::try_from(text.len())
                    .map_err(|_| format!("a TXT text of {} bytes is over 255", text.len()))?;
                data.push(len);
                data.extend_from_slice(text.as_bytes());
            }
        }
        Data::Srv {
            priority,
            weight,
            port,
            target,
        } => {
            for number in [priority, weight, port] {
                data.extend_from_slice(&number.to_be_bytes());
            }
            put_name(&mut data, target)?;
        }
        Data::Other(_, bytes) => data.extend_from_slice(bytes),
    }
    let len = u16::try_from(data.len()).map_err(|_| "a record's data is over 65535 bytes")?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&data);
    Ok(())
}

/// Reads a message from the front.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        let bytes = self
            .bytes
            .get(self.at..self.at + n)
            .ok_or_else(|| format!("the message ends at {}, inside a field", self.bytes.len()))?;
        self.at += n;
        Ok(bytes)
    }

    fn u16(&mut self) -> Result<u16, String> {
        let bytes = self.take(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Result<u32, String> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// A name, following pointers, and moving past it where it's written.
    fn name(&mut self) -> Result<String, String> {
        let (name, end) = name_at(self.bytes, self.at)?;
        self.at = end;
        Ok(name)
    }

    fn record(&mut self) -> Result<Record, String> {
        let name = self.name()?;
        let code = self.u16()?;
        let class = self.u16()?;
        let ttl = self.u32()?;
        let len = self.u16()? as usize;
        let start = self.at;
        let bytes = self.take(len)?;
        let data = match Type::from_code(code) {
            Type::A => {
                let octets: [u8; 4] = bytes
                    .try_into()
                    .map_err(|_| format!("an A record of {len} bytes, not 4"))?;
                Data::A(Ipv4Addr::from(octets))
            }
            Type::Ptr => Data::Ptr(name_at(self.bytes, start)?.0),
            Type::Txt => {
                let mut texts = Vec::new();
                let mut at = 0;
                while at < bytes.len() {
                    let len = bytes[at] as usize;
                    let text = bytes
                        .get(at + 1..at + 1 + len)
                        .ok_or("a TXT text runs past its record")?;
                    texts.push(String::from_utf8_lossy(text).into_owned());
                    at += 1 + len;
                }
                Data::Txt(texts)
            }
            Type::Srv => {
                if len < 7 {
                    return Err(format!("an SRV record of {len} bytes is too short"));
                }
                let number = |at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
                Data::Srv {
                    priority: number(0),
                    weight: number(2),
                    port: number(4),
                    target: name_at(self.bytes, start + 6)?.0,
                }
            }
            _ => Data::Other(code, bytes.to_vec()),
        };
        Ok(Record {
            name,
            ttl,
            flush: class & TOP != 0,
            data,
        })
    }
}

/// The name written at `at` in `bytes`, and where what follows it starts.
fn name_at(bytes: &[u8], mut at: usize) -> Result<(String, usize), String> {
    let mut labels: Vec<String> = Vec::new();
    let mut end = None;
    let mut jumps = 0;
    let mut length = 0;
    loop {
        let len = *bytes.get(at).ok_or("a name runs past the message")? as usize;
        if len & 0xc0 == 0xc0 {
            let low = *bytes.get(at + 1).ok_or("a pointer runs past the message")? as usize;
            end.get_or_insert(at + 2);
            jumps += 1;
            if jumps > JUMPS {
                return Err("a name's pointers loop".to_owned());
            }
            at = (len & 0x3f) << 8 | low;
            continue;
        }
        if len & 0xc0 != 0 {
            return Err(format!("a label length of {len:#x} isn't one DNS has"));
        }
        if len == 0 {
            let end = end.unwrap_or(at + 1);
            return Ok((labels.join("."), end));
        }
        let label = bytes
            .get(at + 1..at + 1 + len)
            .ok_or("a label runs past the message")?;
        length += len + 1;
        if length > NAME {
            return Err(format!("a name longer than {NAME} bytes"));
        }
        labels.push(escape(&String::from_utf8_lossy(label)));
        at += 1 + len;
    }
}

#[cfg(test)]
mod tests;
