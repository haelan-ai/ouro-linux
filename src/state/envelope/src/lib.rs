// SPDX-License-Identifier: MPL-2.0

//! The per-node rules of envelopes, as one pure function: [`step`] takes a
//! node's state and one event, and gives the next state and its results.
//! No input or output happens here: the node runs this function, and the
//! explorer (`explore`) runs the same one over every order of events, so
//! the rules it checks are the rules that ship (the fleet distribution
//! design, rules R1 to R20, invariants I1 to I7).
//!
//! An envelope is a signed **header** that names its **content** by digest.
//! The header says who and in what order: the envelope's name, its serial,
//! the headers it was made from, the members it's for, those `except:`ed,
//! and its signer. The content says what: config documents or one intent,
//! and the waves.
//!
//! ```text
//! header  resolver  serial 4  parents [3's digest]  members [a, b, c]
//!         except [c]  content 3f9a…  signer ops
//! content documents  network/network.Resolver.v1.configuration/default: nameservers…
//!         waves 1
//! ```
//!
//! The signature itself is checked before an event gets here: a header
//! reaches [`step`] only once it verifies against the config CA. What the
//! signer may change, and whether it's revoked, are [`Facts`] the node
//! asks pki and trust for.

#[cfg(test)]
mod explore;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

pub use protocol::history::Hash as Digest;

/// One signed header (R2).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Header {
    /// The envelope's name, one per organization (R1).
    pub name: String,
    pub serial: u64,
    /// The digests of the headers it was made from: none for the first,
    /// one for each serial after, two where it joins a fork (T23).
    pub parents: Vec<Digest>,
    /// The members it's for, as the client resolved them when it was
    /// signed (R4); `None` for every member, those joining later too.
    pub members: Option<Vec<String>>,
    /// The members that release its records and keep their values (R9).
    pub except: Vec<String>,
    pub content: Digest,
    /// How many members apply at a time; `None` for `waves all`, every member at
    /// once (R18). In the header, so the content is exactly the documents
    /// an apply holds; the order still hangs on the content alone (R12).
    pub waves: Option<usize>,
    /// How long each member's own readiness must hold, by its own clock,
    /// before it's proven (R15), as a duration: `30s`, `10m`, `1h`, which
    /// the node reads; beside `waves`, and as explicit.
    pub soak: String,
    pub signer: String,
}

impl Header {
    /// The bytes a signature covers, after the type tag that keeps them
    /// from being read as another signed form (M9).
    pub fn encode(&self) -> String {
        let mut text = format!("envelope {}\nserial {}\n", self.name, self.serial);
        for parent in &self.parents {
            text.push_str(&format!("parent {parent}\n"));
        }
        match &self.members {
            None => text.push_str("members all\n"),
            Some(members) => {
                for member in members {
                    text.push_str(&format!("member {member}\n"));
                }
            }
        }
        for member in &self.except {
            text.push_str(&format!("except {member}\n"));
        }
        text.push_str(&format!("content {}\n", self.content));
        match self.waves {
            None => text.push_str("waves all\n"),
            Some(size) => text.push_str(&format!("waves {size}\n")),
        }
        text.push_str(&format!("soak {}\n", self.soak));
        text.push_str(&format!("signer {}\n", self.signer));
        text
    }

    pub fn digest(&self) -> Digest {
        Digest::of(self.encode().as_bytes())
    }

    /// The header `text` is, as [`Header::encode`] writes it, or what's
    /// wrong with it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        let name = lines
            .next()
            .and_then(|line| line.strip_prefix("envelope "))
            .filter(|name| !name.is_empty() && !name.contains(char::is_whitespace))
            .ok_or("an envelope's header starts with its name, envelope <name>")?;
        let mut header = Self {
            name: name.to_owned(),
            serial: 0,
            parents: Vec::new(),
            members: Some(Vec::new()),
            except: Vec::new(),
            content: Digest([0; 32]),
            waves: None,
            soak: String::new(),
            signer: String::new(),
        };
        let (mut serial, mut content, mut waves, mut signer) = (false, false, false, false);
        let mut soak = false;
        for line in lines {
            let (key, value) = line
                .split_once(' ')
                .ok_or_else(|| format!("{line:?} is no line of a header"))?;
            let digest = || Digest::parse(value).ok_or_else(|| format!("{value} isn't a SHA-256"));
            match key {
                "serial" if !serial => {
                    header.serial = value
                        .parse()
                        .map_err(|_| format!("serial {value} isn't a number"))?;
                    serial = true;
                }
                "parent" => header.parents.push(digest()?),
                "members" if value == "all" => header.members = None,
                "member" => match &mut header.members {
                    Some(members) => members.push(value.to_owned()),
                    None => return Err("a header lists members, or says all".to_owned()),
                },
                "except" => header.except.push(value.to_owned()),
                "content" if !content => {
                    header.content = digest()?;
                    content = true;
                }
                "waves" if !waves => {
                    header.waves =
                        match value {
                            "all" => None,
                            size => Some(size.parse().ok().filter(|size| *size > 0).ok_or_else(
                                || format!("waves {size} is neither all nor a count"),
                            )?),
                        };
                    waves = true;
                }
                "soak" if !soak && !value.is_empty() && !value.contains(' ') => {
                    header.soak = value.to_owned();
                    soak = true;
                }
                "signer" if !signer => {
                    header.signer = value.to_owned();
                    signer = true;
                }
                _ => {
                    return Err(format!(
                        "{line:?} is no line of a header, or is written twice"
                    ));
                }
            }
        }
        if !(serial && content && waves && soak && signer) {
            return Err("a header names its serial, content, waves, soak and signer".to_owned());
        }
        if header.encode() != text {
            return Err("a header is written in its own order, one line each".to_owned());
        }
        Ok(header)
    }

    /// Whether `member` is listed, given who the members are now.
    pub fn lists(&self, member: &str) -> bool {
        match &self.members {
            None => true,
            Some(members) => members.iter().any(|m| m == member),
        }
    }
}

/// What an envelope changes (R17): config documents, each by
/// `<namespace>/<type>/<id>`, or one intent. Its digest is the SHA-256 of
/// its text as sent, the documents as an apply holds them, which the
/// config library reads.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Content {
    pub digest: Digest,
    /// Each document's spec.
    pub documents: BTreeMap<String, String>,
    /// Those of a permanent kind, such as a revocation: delivered, and
    /// held by no authority (R11).
    pub permanent: BTreeSet<String>,
    /// The one intent it carries instead, such as `node/node.Reboot.v1.action`.
    pub intent: Option<String>,
}

impl Content {
    /// What its signer must be permitted to change: every document and the
    /// intent.
    fn changes(&self) -> impl Iterator<Item = &String> {
        self.documents.keys().chain(&self.intent)
    }
}

/// Who holds a record (R5).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Authority {
    /// The node itself: a local apply sets it.
    Node,
    /// One envelope, by name.
    Envelope(String),
}

/// One config record.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Record {
    pub spec: String,
    /// `None` for a permanent kind (R11).
    pub authority: Option<Authority>,
    /// The envelope that released it to the node, while no local apply
    /// has touched it since (R9): that envelope may take it back.
    pub release: Option<String>,
    /// Set by a break-glass edit: the envelope that holds it takes no
    /// newer serial until it's cleared or excepted.
    pub overridden: bool,
}

/// What a node holds of one envelope (R19): its head.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Head {
    pub serial: u64,
    pub header: Digest,
    pub content: Digest,
    /// The records it put here, which a later serial prunes against
    /// (R10): never a permanent kind's.
    pub records: BTreeSet<String>,
}

/// What survives a reboot: the records, each envelope's head, and the
/// intents run.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Saved {
    pub records: BTreeMap<String, Record>,
    pub heads: BTreeMap<String, Head>,
    /// The contents whose intent this node has run (R17).
    pub ran: BTreeSet<Digest>,
}

/// One node's state.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Node {
    /// This node's member name.
    pub me: String,
    /// The members of its cluster now, for `members: all`.
    pub members: BTreeSet<String>,
    /// What's saved, as of the last save.
    pub saved: Saved,
    /// What's in force: `saved`, or an apply after it that isn't saved
    /// yet.
    pub live: Saved,
    /// An apply committed and not yet saved: the envelope's name.
    pub unsaved: Option<String>,
    /// The headers this node knows, which it keeps for members that were
    /// away to walk (decision: members keep headers).
    pub headers: BTreeMap<Digest, Header>,
    /// The contents this node holds: only those whose header lists it.
    pub contents: BTreeMap<Digest, Content>,
    /// Each member proven for a content, by a verified result (R13).
    pub proven: BTreeSet<(String, Digest)>,
}

impl Node {
    pub fn new(me: &str, members: &[&str]) -> Self {
        Self {
            me: me.to_owned(),
            members: members.iter().map(|m| (*m).to_owned()).collect(),
            saved: Saved::default(),
            live: Saved::default(),
            unsaved: None,
            headers: BTreeMap::new(),
            contents: BTreeMap::new(),
            proven: BTreeSet::new(),
        }
    }
}

/// What the node asks of pki and trust.
pub trait Facts {
    /// Whether `signer`'s certificate permits changing `id`, a document or
    /// an intent (R3).
    fn permits(&self, signer: &str, id: &str) -> bool;
    /// Whether `signer` is revoked on this node.
    fn revoked(&self, signer: &str) -> bool;
}

/// One thing that happens to a node.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Event {
    /// A header that verifies, from the API or from a member.
    Header(Header),
    /// A content, from a member; held only when a known header lists this
    /// node for it (I8).
    Content(Content),
    /// A member's verified result: proven for a content (R13, R15).
    Proven { member: String, content: Digest },
    /// A local signed apply: a spec, or `None` to delete.
    Local { id: String, spec: Option<String> },
    /// A break-glass edit at the console.
    BreakGlass { id: String, spec: String },
    /// The person clears a break-glass edit.
    Clear { id: String },
    /// The apply in force is written to the state partition.
    Save,
    /// This node's own readiness held for the soak, by its own clock,
    /// for envelope `name`'s head (R15).
    Soaked { name: String },
    /// The cluster's members change.
    Members(BTreeSet<String>),
    /// Power is cut, and the node boots again from what's saved.
    Reboot,
    /// At boot, a kept apply of an envelope, as the saved slots hold it:
    /// checked when it was applied, and its signature again now. Only the
    /// newest serial is kept, so it becomes the head as it is, if it's
    /// newer than the one the node holds (R20). What the slot kept says
    /// what applied here, since the node's own name isn't known yet so
    /// early: a content, its records; none, a header alone.
    Restore { header: Header, content: Content },
    /// The node learns its own name, as the cluster names it: what an
    /// `except:` released, which a restore at boot held for the envelope
    /// until then, is released again (R9).
    Named { me: String },
}

/// One result of a step.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Output {
    /// The node wants this content from a member.
    Fetch(Digest),
    /// An envelope is refused on this node, and why.
    Refused { name: String, why: String },
    /// An envelope waits for its wave: the members ahead of this node not
    /// proven yet (R14).
    Waiting { name: String, on: Vec<String> },
    /// A local apply is refused, and why.
    Denied { id: String, why: String },
    /// This node's result for a content, signed and quoted elsewhere:
    /// applied and saved.
    Applied { name: String, content: Digest },
    /// Applied, saved, nothing held, and ready through the soak (R15).
    Proven { name: String, content: Digest },
    /// Run this intent, recorded as run before this (R17).
    Run { intent: String, content: Digest },
}

/// The next state of `node` after `event`, and what it does.
pub fn step(node: &mut Node, event: Event, facts: &impl Facts) -> Vec<Output> {
    let mut out = Vec::new();
    match event {
        Event::Header(header) => {
            let name = header.name.clone();
            node.headers.insert(header.digest(), header);
            advance(node, &name, facts, &mut out);
        }
        Event::Content(content) => {
            let digest = content.digest;
            let listed = node
                .headers
                .values()
                .any(|h| h.content == digest && listing(node, h));
            if !listed {
                return out;
            }
            node.contents.insert(digest, content);
            for name in names(node, digest) {
                advance(node, &name, facts, &mut out);
            }
        }
        Event::Proven { member, content } => {
            node.proven.insert((member, content));
            for name in names(node, content) {
                advance(node, &name, facts, &mut out);
            }
        }
        Event::Local { id, spec } => local(node, &id, spec, &mut out),
        Event::BreakGlass { id, spec } => {
            let record = node.live.records.entry(id).or_insert(Record {
                spec: String::new(),
                authority: Some(Authority::Node),
                release: None,
                overridden: false,
            });
            record.spec = spec;
            record.overridden = true;
            node.unsaved.get_or_insert_with(String::new);
        }
        Event::Clear { id } => {
            if let Some(record) = node.live.records.get_mut(&id)
                && record.overridden
            {
                record.overridden = false;
                node.unsaved.get_or_insert_with(String::new);
                let held = held_by(record);
                if let Some(name) = held {
                    advance(node, &name, facts, &mut out);
                }
            }
        }
        Event::Save => {
            if let Some(name) = node.unsaved.take() {
                node.saved = node.live.clone();
                if let Some(head) = node.saved.heads.get(&name)
                    && listing_head(node, &name)
                {
                    out.push(Output::Applied {
                        name: name.clone(),
                        content: head.content,
                    });
                }
                if let Some(content) = intent_due(node, &name) {
                    out.push(content);
                }
            }
        }
        Event::Soaked { name } => {
            if node.unsaved.is_none()
                && let Some(head) = node.saved.heads.get(&name)
                && listing_head(node, &name)
                && !head.records.iter().any(|id| {
                    node.saved
                        .records
                        .get(id)
                        .is_some_and(|record| record.overridden)
                })
            {
                let content = head.content;
                node.proven.insert((node.me.clone(), content));
                out.push(Output::Proven { name, content });
            }
        }
        Event::Members(members) => {
            node.members = members;
            let names: Vec<String> = node.headers.values().map(|h| h.name.clone()).collect();
            for name in names.into_iter().collect::<BTreeSet<_>>() {
                advance(node, &name, facts, &mut out);
            }
        }
        Event::Restore { header, content } => {
            let newer = node
                .saved
                .heads
                .get(&header.name)
                .is_none_or(|head| head.serial < header.serial);
            if newer && node.unsaved.is_none() {
                let kept = !content.documents.is_empty() || content.intent.is_some();
                if kept {
                    put(&mut node.saved, &header, &content);
                    // Kept, its intent ran: recorded before it acted.
                    if content.intent.is_some() {
                        node.saved.ran.insert(content.digest);
                    }
                    node.contents.insert(content.digest, content);
                } else {
                    let held: BTreeSet<String> = node
                        .saved
                        .heads
                        .get(&header.name)
                        .map(|h| h.records.clone())
                        .unwrap_or_default();
                    for id in &held {
                        node.saved.records.remove(id);
                    }
                    node.saved
                        .heads
                        .insert(header.name.clone(), head(&header, BTreeSet::new()));
                }
                node.live = node.saved.clone();
                node.headers.insert(header.digest(), header);
            }
        }
        Event::Named { me } => {
            node.me = me;
            let excepting: Vec<Header> = node
                .saved
                .heads
                .values()
                .filter_map(|head| node.headers.get(&head.header))
                .filter(|h| h.lists(&node.me) && h.except.contains(&node.me))
                .cloned()
                .collect();
            for header in excepting {
                let me = node.me.clone();
                aside(&mut node.saved, &header, &me);
                aside(&mut node.live, &header, &me);
            }
        }
        Event::Reboot => {
            node.live = node.saved.clone();
            node.unsaved = None;
            node.proven.clear();
        }
    }
    out
}

/// The run of `name`'s intent, once its apply is saved, if this node is
/// listed and hasn't run it: recorded before it acts (R17, I6).
fn intent_due(node: &mut Node, name: &str) -> Option<Output> {
    let head = node.saved.heads.get(name)?;
    let content = node.contents.get(&head.content)?;
    let intent = content.intent.clone()?;
    let digest = head.content;
    if !listing_head(node, name) || node.saved.ran.contains(&digest) {
        return None;
    }
    node.saved.ran.insert(digest);
    node.live.ran.insert(digest);
    Some(Output::Run {
        intent,
        content: digest,
    })
}

/// A local apply (R6): an envelope's record keeps its spec, and the same
/// spec changes nothing; the node's own records take it, clearing a
/// release mark.
fn local(node: &mut Node, id: &str, spec: Option<String>, out: &mut Vec<Output>) {
    match node.live.records.get(id) {
        Some(Record {
            authority: Some(Authority::Envelope(name)),
            spec: current,
            ..
        }) => {
            if spec.as_ref() != Some(current) {
                out.push(Output::Denied {
                    id: id.to_owned(),
                    why: format!("{id} is held by envelope {name}"),
                });
            }
        }
        Some(Record {
            authority: None, ..
        }) => out.push(Output::Denied {
            id: id.to_owned(),
            why: format!("{id} is of a permanent kind"),
        }),
        _ => {
            match spec {
                Some(spec) => {
                    node.live.records.insert(
                        id.to_owned(),
                        Record {
                            spec,
                            authority: Some(Authority::Node),
                            release: None,
                            overridden: false,
                        },
                    );
                }
                None => {
                    node.live.records.remove(id);
                }
            }
            node.unsaved.get_or_insert_with(String::new);
        }
    }
}

/// The envelope holding `record`, if one does.
fn held_by(record: &Record) -> Option<String> {
    match &record.authority {
        Some(Authority::Envelope(name)) => Some(name.clone()),
        _ => None,
    }
}

/// The envelopes whose known headers name `content`.
fn names(node: &Node, content: Digest) -> BTreeSet<String> {
    node.headers
        .values()
        .filter(|h| h.content == content)
        .map(|h| h.name.clone())
        .collect()
}

/// Whether `header` is for this node: listed, and not excepted.
fn listing(node: &Node, header: &Header) -> bool {
    header.lists(&node.me) && !header.except.contains(&node.me)
}

/// Whether `name`'s saved head is for this node.
fn listing_head(node: &Node, name: &str) -> bool {
    node.saved
        .heads
        .get(name)
        .and_then(|head| node.headers.get(&head.header))
        .is_some_and(|header| listing(node, header))
}

/// The header `name` should move to from its head, if one: the newest
/// header that chains to the head (R3), where every other known header
/// after the head is one it was made from, so two serials made from one
/// parent are never both applied (I4). `Err` names a fork.
fn target<'a>(
    node: &'a Node,
    name: &str,
    facts: &impl Facts,
) -> Result<Option<&'a Header>, String> {
    let head = node.live.heads.get(name);
    let from = head.map(|h| h.header);
    let serial = head.map_or(0, |h| h.serial);
    // Every known header after the head: those whose ancestry reaches it.
    let after: Vec<&Header> = node
        .headers
        .values()
        .filter(|h| h.name == name && h.serial > serial)
        .filter(|h| reaches(node, h, from))
        .collect();
    let Some(newest) = after.iter().max_by_key(|h| h.serial) else {
        return Ok(None);
    };
    let ancestry = ancestors(node, newest);
    if let Some(sibling) = after
        .iter()
        .find(|h| h.digest() != newest.digest() && !ancestry.contains(&h.digest()))
    {
        return Err(format!(
            "serials {} and {} were both made from one parent: a serial made from both is needed",
            sibling.serial, newest.serial
        ));
    }
    if facts.revoked(&newest.signer) {
        return Err(format!(
            "serial {} was signed by {}, which is revoked",
            newest.serial, newest.signer
        ));
    }
    Ok(Some(newest))
}

/// Whether `header`'s ancestry, through the headers known, reaches `from`
/// (or the start, for `None`).
fn reaches(node: &Node, header: &Header, from: Option<Digest>) -> bool {
    let mut stack = vec![header];
    let mut seen = BTreeSet::new();
    while let Some(h) = stack.pop() {
        if !seen.insert(h.digest()) {
            continue;
        }
        if h.parents.is_empty() && from.is_none() {
            return true;
        }
        for parent in &h.parents {
            if Some(*parent) == from {
                return true;
            }
            if let Some(p) = node.headers.get(parent) {
                stack.push(p);
            }
        }
    }
    false
}

/// `header` and every known header it was made from.
fn ancestors(node: &Node, header: &Header) -> BTreeSet<Digest> {
    let mut stack = vec![header.clone()];
    let mut seen = BTreeSet::new();
    while let Some(h) = stack.pop() {
        if !seen.insert(h.digest()) {
            continue;
        }
        stack.extend(
            h.parents
                .iter()
                .filter_map(|p| node.headers.get(p))
                .cloned(),
        );
    }
    seen
}

/// The members in order over `content`, to cut into waves (R12): ordered by
/// SHA-256 of the content digest and the member, so a new serial of the
/// same content keeps the order.
pub fn order(content: Digest, members: &[String]) -> Vec<String> {
    let mut keyed: Vec<(Digest, String)> = members
        .iter()
        .map(|member| {
            let mut bytes = content.0.to_vec();
            bytes.extend_from_slice(member.as_bytes());
            (Digest::of(&bytes), member.clone())
        })
        .collect();
    keyed.sort();
    keyed.into_iter().map(|(_, member)| member).collect()
}

/// The members ahead of this node for `header`'s content: every member of
/// an earlier wave (R14).
fn ahead(node: &Node, header: &Header) -> Vec<String> {
    let Some(size) = header.waves else {
        return Vec::new();
    };
    let listed: Vec<String> = match &header.members {
        Some(members) => members.clone(),
        None => node.members.iter().cloned().collect(),
    };
    let listed: Vec<String> = listed
        .into_iter()
        .filter(|m| !header.except.contains(m))
        .collect();
    let order = order(header.content, &listed);
    let Some(at) = order.iter().position(|m| *m == node.me) else {
        return Vec::new();
    };
    let wave = at / size.max(1);
    order.into_iter().take(wave * size.max(1)).collect()
}

/// Moves envelope `name` on as far as the rules allow.
fn advance(node: &mut Node, name: &str, facts: &impl Facts, out: &mut Vec<Output>) {
    // One apply waits for its save before the next.
    if node.unsaved.is_some() {
        return;
    }
    let header = match target(node, name, facts) {
        Ok(Some(header)) => header.clone(),
        Ok(None) => return,
        Err(why) => {
            out.push(Output::Refused {
                name: name.to_owned(),
                why,
            });
            return;
        }
    };
    let mut live = node.live.clone();
    let held: BTreeSet<String> = live
        .heads
        .get(name)
        .map(|h| h.records.clone())
        .unwrap_or_default();

    // Excepted, or not listed: nothing of its content applies here.
    if aside(&mut live, &header, &node.me) {
        commit(node, name, live);
        return;
    }
    // Listed: the content, checked and gated.
    let Some(content) = node.contents.get(&header.content).cloned() else {
        out.push(Output::Fetch(header.content));
        return;
    };
    if let Some(id) = content
        .changes()
        .find(|id| !facts.permits(&header.signer, id))
    {
        out.push(Output::Refused {
            name: name.to_owned(),
            why: format!("{} may not change {id}", header.signer),
        });
        return;
    }
    if let Some(id) = held
        .iter()
        .find(|id| live.records.get(*id).is_some_and(|r| r.overridden))
    {
        out.push(Output::Refused {
            name: name.to_owned(),
            why: format!("{id} was changed by break-glass: clear it, or except this node"),
        });
        return;
    }
    let waiting: Vec<String> = ahead(node, &header)
        .into_iter()
        .filter(|m| !node.proven.contains(&(m.clone(), header.content)))
        .collect();
    if !waiting.is_empty() {
        out.push(Output::Waiting {
            name: name.to_owned(),
            on: waiting,
        });
        return;
    }
    // Who holds each record now (R7, R8).
    for (id, spec) in &content.documents {
        if content.permanent.contains(id) {
            continue;
        }
        let Some(record) = live.records.get(id) else {
            continue;
        };
        let adopts = match &record.authority {
            Some(Authority::Envelope(other)) => other == name,
            Some(Authority::Node) => {
                &record.spec == spec || record.release.as_deref() == Some(name)
            }
            None => false,
        };
        if !adopts {
            out.push(Output::Refused {
                name: name.to_owned(),
                why: format!("{id} is held by {} with another spec", holder(record)),
            });
            return;
        }
    }
    put(&mut live, &header, &content);
    commit(node, name, live);
}

/// `header` in `live` where its content doesn't apply, and whether so: a
/// node `except:`ed releases its records at once, values kept, with a
/// release mark (R9, R16); a node not listed deletes them (R10) and keeps
/// only the header.
fn aside(live: &mut Saved, header: &Header, me: &str) -> bool {
    let name = &header.name;
    let held: BTreeSet<String> = live
        .heads
        .get(name)
        .map(|h| h.records.clone())
        .unwrap_or_default();
    if header.lists(me) && header.except.iter().any(|m| m == me) {
        for id in &held {
            if let Some(record) = live.records.get_mut(id) {
                record.authority = Some(Authority::Node);
                record.release = Some(name.clone());
            }
        }
    } else if !header.lists(me) {
        for id in &held {
            live.records.remove(id);
        }
    } else {
        return false;
    }
    live.heads
        .insert(name.clone(), head(header, BTreeSet::new()));
    true
}

/// `header`'s content in force in `live`, and its head: what it sets,
/// held by it, and what the serial before held and this one doesn't, gone
/// (R10).
fn put(live: &mut Saved, header: &Header, content: &Content) {
    let name = &header.name;
    let held: BTreeSet<String> = live
        .heads
        .get(name)
        .map(|h| h.records.clone())
        .unwrap_or_default();
    let mut records = BTreeSet::new();
    for (id, spec) in &content.documents {
        let permanent = content.permanent.contains(id);
        live.records.insert(
            id.clone(),
            Record {
                spec: spec.clone(),
                authority: (!permanent).then(|| Authority::Envelope(name.clone())),
                release: None,
                overridden: false,
            },
        );
        if !permanent {
            records.insert(id.clone());
        }
    }
    for id in held.difference(&records) {
        live.records.remove(id);
    }
    live.heads.insert(name.clone(), head(header, records));
}

fn head(header: &Header, records: BTreeSet<String>) -> Head {
    Head {
        serial: header.serial,
        header: header.digest(),
        content: header.content,
        records,
    }
}

fn holder(record: &Record) -> String {
    match &record.authority {
        Some(Authority::Envelope(name)) => format!("envelope {name}"),
        Some(Authority::Node) => "the node".to_owned(),
        None => "no one".to_owned(),
    }
}

/// `live` in force, waiting for its save.
fn commit(node: &mut Node, name: &str, live: Saved) {
    node.live = live;
    node.unsaved = Some(name.to_owned());
}
