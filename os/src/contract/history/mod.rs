// SPDX-License-Identifier: MPL-2.0

//! The node's history, on git's model and a small part of it. Every change
//! to the node's config, and every intent, such as a reboot, is a change:
//! its number, who asked and when, the verdicts, the intent it was if it
//! was one, and the config after it, as a tree that names each document by
//! the hash of its spec, stored once, as git stores blobs. Each change
//! names the one before it by its hash, so editing or dropping one breaks
//! every hash after it. Objects are text, named by their SHA-256:
//!
//! ```text
//! blob                          tree                          change
//! <the document's spec, YAML>   <hash> <address>              number 12
//!                               <hash> <address>              parent <hash>
//!                                                             tree <hash>
//!                                                             time 1797120000
//!                                                             requester admin
//!                                                             intent node.Reboot.v1.action/…
//!                                                             verdict <document>: accepted
//! ```
//!
//! On disk, `segment` lays objects out in segments, each started by the
//! change it carries on from, whole, so the oldest can be dropped and the
//! history still reads, as a shallow clone of git does.

pub mod segment;

/// What the history needs from whatever it runs on, which a platform
/// provides: a register each change's hash extends, which a reboot doesn't
/// reset and the history starts again from zeros each boot; and a
/// checkpoint, extended now and then with the newest change's hash, that
/// outlasts a power cut.
pub trait Platform {
    /// Why the platform couldn't.
    type Error;

    /// Extends the register with a change's hash.
    fn extend_history(&mut self, change: &[u8; 32]) -> Result<(), Self::Error>;

    /// Extends the checkpoint with the newest change's hash.
    fn extend_checkpoint(&mut self, change: &[u8; 32]) -> Result<(), Self::Error>;

    /// Starts the register again from zeros.
    fn reset_history(&mut self) -> Result<(), Self::Error>;
}

use std::{collections::BTreeMap, fmt};

/// The protocol's SHA-256, which the history names its objects by.
pub use crate::sha256;

/// The history's chained value after `value` is extended with `change`:
/// SHA-256 over the two, as an extend-only register extends.
pub fn extend(value: [u8; 32], change: &Hash) -> [u8; 32] {
    let mut both = value.to_vec();
    both.extend_from_slice(&change.0);
    sha256(&both)
}

/// What a frame of the checkpoint index that isn't a checkpoint extends it
/// with: the SHA-256 of what it says of `head`, the newest change when it
/// was written, and `boot`, the boot it's of (`-` for none): `down <head>
/// <boot>` for a boot's orderly end, or with `ended`, how the boot before
/// ended, `boot <head> <boot> orderly|unclean` for a boot's start. The node
/// extends the index with it, and a client replays the index with it.
pub fn frame(head: &Hash, boot: &str, ended: Option<bool>) -> Hash {
    let boot = if boot.is_empty() { "-" } else { boot };
    let said = match ended {
        None => format!("down {head} {boot}"),
        Some(orderly) => format!(
            "boot {head} {boot} {}",
            if orderly { "orderly" } else { "unclean" }
        ),
    };
    Hash::of(said.as_bytes())
}

/// An object's name: the SHA-256 of its text.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hash(pub [u8; 32]);

impl Hash {
    pub fn of(bytes: &[u8]) -> Self {
        Self(sha256(bytes))
    }

    pub fn parse(hex: &str) -> Option<Self> {
        if hex.len() != 64 {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
        }
        Some(Self(out))
    }
}

impl fmt::Display for Hash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for Hash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

/// One change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// Counting from 1, the node's first.
    pub number: u64,
    pub parent: Option<Hash>,
    /// The config after it.
    pub tree: Hash,
    /// Seconds since the Unix epoch.
    pub time: u64,
    pub requester: String,
    /// The intent it was, by address, if it was one, such as a reboot;
    /// none for an apply of config.
    pub intent: Option<String>,
    /// Each document's verdict, one a line.
    pub verdicts: Vec<String>,
    /// For a known-good mark, a blob of what the node observed then: each
    /// `.state` record's address and spec.
    pub observed: Option<Hash>,
    /// Who signed it, on a node that takes only signed config.
    pub signer: Option<String>,
    /// For an agent's memory, a blob of it, as the inference plugin
    /// kept it.
    pub memory: Option<Hash>,
    /// The agent's memory, by its ID, whose proposal this change applied.
    pub based_on: Option<String>,
    /// The persisted records as they stood (a tree, address → blob, as
    /// config's): carried from the change before unless this one changed
    /// them, so the newest change names them all.
    pub records: Option<Hash>,
}

/// What a change records beside the config after it.
#[derive(Clone, Debug, Default)]
pub struct Header {
    pub requester: String,
    pub time: u64,
    pub verdicts: Vec<String>,
    pub intent: Option<String>,
    pub signer: Option<String>,
    /// A known-good mark's observed state, as text.
    pub observed: Option<String>,
    /// An agent's memory, as text.
    pub memory: Option<String>,
    /// The memory, by its ID, whose proposal it applied.
    pub based_on: Option<String>,
    /// The persisted records now, address → spec, when they changed: a
    /// change of its own when nothing else did.
    pub records: Option<BTreeMap<String, String>>,
}

/// How large an agent's memory the history keeps whole: past it, only
/// its hash, so a few large runs can't crowd the history out.
const MEMORY_KEPT: usize = 256 << 10;

/// One object, as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Object {
    Blob(String),
    Tree(BTreeMap<String, Hash>),
    Change(Box<Change>),
}

impl Object {
    pub fn encode(&self) -> Vec<u8> {
        let text = match self {
            Self::Blob(spec) => format!("blob\n{spec}"),
            Self::Tree(entries) => {
                let mut text = "tree\n".to_owned();
                for (address, hash) in entries {
                    text.push_str(&format!("{hash} {}\n", one_line(address)));
                }
                text
            }
            Self::Change(change) => {
                let mut text = format!("change\nnumber {}\n", change.number);
                if let Some(parent) = change.parent {
                    text.push_str(&format!("parent {parent}\n"));
                }
                text.push_str(&format!(
                    "tree {}\ntime {}\nrequester {}\n",
                    change.tree,
                    change.time,
                    one_line(&change.requester)
                ));
                if let Some(intent) = &change.intent {
                    text.push_str(&format!("intent {}\n", one_line(intent)));
                }
                for verdict in &change.verdicts {
                    text.push_str(&format!("verdict {}\n", one_line(verdict)));
                }
                if let Some(observed) = change.observed {
                    text.push_str(&format!("observed {observed}\n"));
                }
                if let Some(memory) = change.memory {
                    text.push_str(&format!("memory {memory}\n"));
                }
                if let Some(based_on) = &change.based_on {
                    text.push_str(&format!("based-on {}\n", one_line(based_on)));
                }
                if let Some(signer) = &change.signer {
                    text.push_str(&format!("signer {}\n", one_line(signer)));
                }
                if let Some(records) = change.records {
                    text.push_str(&format!("records {records}\n"));
                }
                text
            }
        };
        text.into_bytes()
    }

    /// The object `bytes` encode, if they are its one encoding: what
    /// `encode` writes for it, byte for byte, so the bytes hashed are the
    /// bytes read and no two texts read as one object.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        Self::read(bytes).filter(|object| object.encode() == bytes)
    }

    fn read(bytes: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(bytes).ok()?;
        let (kind, body) = text.split_once('\n')?;
        match kind {
            "blob" => Some(Self::Blob(body.to_owned())),
            "tree" => {
                let mut entries = BTreeMap::new();
                for line in lines(body)? {
                    let (hash, address) = line.split_once(' ')?;
                    entries.insert(address.to_owned(), Hash::parse(hash)?);
                }
                Some(Self::Tree(entries))
            }
            "change" => {
                let (mut number, mut parent, mut tree, mut time) = (None, None, None, None);
                let (mut requester, mut intent, mut verdicts) = (None, None, Vec::new());
                let (mut observed, mut signer, mut memory, mut based_on) = (None, None, None, None);
                let mut records = None;
                for line in lines(body)? {
                    let (key, value) = line.split_once(' ')?;
                    match key {
                        "number" => number = value.parse().ok(),
                        "parent" => parent = Some(Hash::parse(value)?),
                        "tree" => tree = Hash::parse(value),
                        "time" => time = value.parse().ok(),
                        "requester" => requester = Some(value.to_owned()),
                        "intent" => intent = Some(value.to_owned()),
                        "verdict" => verdicts.push(value.to_owned()),
                        "observed" => observed = Some(Hash::parse(value)?),
                        "memory" => memory = Some(Hash::parse(value)?),
                        "based-on" => based_on = Some(value.to_owned()),
                        "signer" => signer = Some(value.to_owned()),
                        "records" => records = Some(Hash::parse(value)?),
                        _ => return None,
                    }
                }
                Some(Self::Change(Box::new(Change {
                    number: number?,
                    parent,
                    tree: tree?,
                    time: time?,
                    requester: requester?,
                    intent,
                    verdicts,
                    observed,
                    signer,
                    memory,
                    based_on,
                    records,
                })))
            }
            _ => None,
        }
    }

    pub fn hash(&self) -> Hash {
        Hash::of(&self.encode())
    }
}

/// `text` on one line, as a header's value and a tree's address must be.
fn one_line(text: &str) -> String {
    text.replace('\n', " ")
}

/// The lines of a tree's or a change's body, each ended by `\n` and
/// nothing taken off it (`str::lines` would take a `\r`).
fn lines(body: &str) -> Option<impl Iterator<Item = &str>> {
    let body = match body {
        "" => None,
        body => Some(body.strip_suffix('\n')?),
    };
    Some(body.into_iter().flat_map(|body| body.split('\n')))
}

/// How one document differs between a change and the one before it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Difference {
    pub address: String,
    /// Its spec before, or `None` if it was added.
    pub before: Option<String>,
    /// Its spec after, or `None` if it was removed.
    pub after: Option<String>,
}

/// The history held in memory: every object, and the changes in order.
#[derive(Default)]
pub struct History {
    objects: BTreeMap<Hash, Object>,
    changes: Vec<Hash>,
    by_number: BTreeMap<u64, Hash>,
    memories: BTreeMap<Hash, Vec<Hash>>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// The latest change.
    pub fn head(&self) -> Option<Hash> {
        self.changes.last().copied()
    }

    pub fn change(&self, hash: &Hash) -> Option<&Change> {
        match self.objects.get(hash) {
            Some(Object::Change(change)) => Some(&**change),
            _ => None,
        }
    }

    /// The change numbered `number`, if the history still holds it.
    pub fn numbered(&self, number: u64) -> Option<(Hash, &Change)> {
        let hash = *self.by_number.get(&number)?;
        Some((hash, self.change(&hash)?))
    }

    /// Every change it holds, oldest first.
    pub fn changes(&self) -> impl DoubleEndedIterator<Item = (Hash, &Change)> {
        self.changes
            .iter()
            .filter_map(|hash| Some((*hash, self.change(hash)?)))
    }

    /// Adds an object read back from disk, in the order it was written:
    /// a change after its tree and blobs. Returns its hash, or `None` if
    /// it isn't one.
    pub fn insert(&mut self, bytes: &[u8]) -> Option<Hash> {
        let object = Object::decode(bytes)?;
        let hash = Hash::of(bytes);
        if self.objects.contains_key(&hash) {
            return Some(hash);
        }
        if let Object::Change(change) = &object {
            self.index(hash, change.number, change.memory);
        }
        self.objects.insert(hash, object);
        Some(hash)
    }

    // Live appends and replay maintain the same indexes. A number
    // lookup still returns the first occurrence in retained order.
    fn index(&mut self, hash: Hash, number: u64, memory: Option<Hash>) {
        self.by_number.entry(number).or_insert(hash);
        if let Some(id) = memory {
            self.memories.entry(id).or_default().push(hash);
        }
        self.changes.push(hash);
    }

    /// Who signed the applied config: the signer of the newest change
    /// that set config, passing over intents and marks.
    fn vouched(&self) -> Option<String> {
        let mut at = self.head();
        while let Some(change) = at.and_then(|hash| self.change(&hash)) {
            if change.intent.is_none()
                && change.observed.is_none()
                && change.memory.is_none()
                && !self.records_only(change)
            {
                return change.signer.clone();
            }
            at = change.parent;
        }
        None
    }

    // Only reuse an authenticated object when its complete body agrees.
    // A partial replay may still be missing the referenced object.
    fn unchanged(&self, tree: Option<Hash>, address: &str, body: &str) -> Option<Hash> {
        let Object::Tree(entries) = self.objects.get(&tree?)? else {
            return None;
        };
        let hash = *entries.get(address)?;
        (self.blob(&hash)? == body).then_some(hash)
    }

    /// Records a change: the config after it, `config` (address → spec),
    /// and the rest, `header`.
    /// Returns its hash and every object it added, encoded, to keep; or
    /// `None` for an apply that changed nothing, which isn't a change
    /// unless it's signed by someone other than the config's last signer.
    pub fn record(
        &mut self,
        config: &BTreeMap<String, String>,
        header: Header,
    ) -> Option<(Hash, Vec<Vec<u8>>)> {
        let Header {
            requester,
            time,
            verdicts,
            intent,
            signer,
            observed,
            memory,
            based_on,
            records,
        } = header;
        let mut added = Vec::new();
        let mut keep = |text: String| {
            let blob = Object::Blob(text);
            let encoded = blob.encode();
            let hash = Hash::of(&encoded);
            if let std::collections::btree_map::Entry::Vacant(slot) = self.objects.entry(hash) {
                slot.insert(blob);
                added.push(encoded);
            }
            hash
        };
        let observed = observed.map(&mut keep);
        // A memory is kept whole up to `MEMORY_KEPT`; past that, only its
        // hash, which still says which memory it was.
        let memory = memory.map(|text| {
            if text.len() <= MEMORY_KEPT {
                keep(text)
            } else {
                Hash::of(&Object::Blob(text).encode())
            }
        });
        let parent = self.head();
        let before = parent
            .and_then(|p| self.change(&p))
            .map(|c| (c.tree, c.number));
        let records_before = parent.and_then(|p| self.change(&p)).and_then(|c| c.records);
        let mut tree = BTreeMap::new();
        for (address, spec) in config {
            let address = one_line(address);
            if let Some(hash) = self.unchanged(before.map(|(tree, _)| tree), &address, spec) {
                tree.insert(address, hash);
                continue;
            }
            let blob = Object::Blob(spec.clone());
            let encoded = blob.encode();
            let hash = Hash::of(&encoded);
            if let std::collections::btree_map::Entry::Vacant(slot) = self.objects.entry(hash) {
                slot.insert(blob);
                added.push(encoded);
            }
            tree.insert(address, hash);
        }
        let tree = Object::Tree(tree);
        let encoded = tree.encode();
        let tree_hash = Hash::of(&encoded);
        // The persisted records: a tree of their own when given, else as
        // the change before had them.
        let records = match records {
            Some(records) => {
                let mut entries = BTreeMap::new();
                for (address, spec) in records {
                    let address = one_line(&address);
                    if let Some(hash) = self.unchanged(records_before, &address, &spec) {
                        entries.insert(address, hash);
                        continue;
                    }
                    let blob = Object::Blob(spec);
                    let encoded = blob.encode();
                    let hash = Hash::of(&encoded);
                    if let std::collections::btree_map::Entry::Vacant(slot) =
                        self.objects.entry(hash)
                    {
                        slot.insert(blob);
                        added.push(encoded);
                    }
                    entries.insert(address, hash);
                }
                let tree = Object::Tree(entries);
                let encoded = tree.encode();
                let hash = Hash::of(&encoded);
                if let std::collections::btree_map::Entry::Vacant(slot) = self.objects.entry(hash) {
                    slot.insert(tree);
                    added.push(encoded);
                }
                Some(hash)
            }
            None => records_before,
        };
        // An apply that changes nothing isn't a change, unless someone else
        // vouches for the config now: a sign-off of a break-glass edit.
        if intent.is_none()
            && observed.is_none()
            && memory.is_none()
            && records == records_before
            && before.map(|(tree, _)| tree) == Some(tree_hash)
            && self.vouched() == signer
        {
            return None;
        }
        if let std::collections::btree_map::Entry::Vacant(slot) = self.objects.entry(tree_hash) {
            slot.insert(tree);
            added.push(encoded);
        }
        let number = before.map_or(1, |(_, number)| number + 1);
        let change = Object::Change(Box::new(Change {
            number,
            parent,
            tree: tree_hash,
            time,
            requester: one_line(&requester),
            intent: intent.as_deref().map(one_line),
            verdicts: verdicts.iter().map(|verdict| one_line(verdict)).collect(),
            observed,
            signer: signer.as_deref().map(one_line),
            memory,
            based_on: based_on.as_deref().map(one_line),
            records,
        }));
        let encoded = change.encode();
        let hash = Hash::of(&encoded);
        self.index(hash, number, memory);
        self.objects.insert(hash, change);
        added.push(encoded);
        Some((hash, added))
    }

    /// Whether `change` changed nothing but the persisted records: the
    /// node's own, neither config nor anyone's word on it.
    fn records_only(&self, change: &Change) -> bool {
        let parent = change.parent.and_then(|p| self.change(&p));
        change.signer.is_none()
            && parent.is_some_and(|parent| {
                parent.tree == change.tree && parent.records != change.records
            })
    }

    /// The persisted records as the newest change names them: address →
    /// spec.
    pub fn records(&self) -> BTreeMap<String, String> {
        self.head()
            .map(|head| self.records_at(&head))
            .unwrap_or_default()
    }

    /// The persisted records as the change `hash` names them.
    pub fn records_at(&self, hash: &Hash) -> BTreeMap<String, String> {
        self.change(hash)
            .and_then(|change| change.records)
            .map(|tree| self.config(&tree))
            .unwrap_or_default()
    }

    /// Borrow the bodies of a retained snapshot for inspection. Like
    /// records_at, this skips missing bodies. Recovery needs a full check.
    pub fn saved_entries(&self, hash: &Hash) -> impl Iterator<Item = (&str, &str)> + '_ {
        let tree = self
            .change(hash)
            .and_then(|change| self.objects.get(&change.records?));
        let entries = match tree {
            Some(Object::Tree(entries)) => Some(entries),
            _ => None,
        };
        entries
            .into_iter()
            .flatten()
            .filter_map(|(address, id)| self.blob(id).map(|body| (address.as_str(), body)))
    }

    /// Boot needs a complete inventory. A change can legitimately name
    /// no saved records. Once it names a tree, every reference must
    /// resolve before the store can judge recovery for this boot.
    pub fn recovery_snapshot(&self, hash: &Hash) -> Result<BTreeMap<String, String>, String> {
        let change = self
            .change(hash)
            .ok_or_else(|| format!("missing change {hash}"))?;
        let Some(root) = change.records else {
            return Ok(BTreeMap::new());
        };
        self.recovery_tree(&root)
    }

    /// Carry a configuration or saved record tree across a boot boundary
    /// only when every named blob can be recovered.
    pub fn recovery_tree(&self, root: &Hash) -> Result<BTreeMap<String, String>, String> {
        let Some(Object::Tree(entries)) = self.objects.get(root) else {
            return Err(format!("missing saved record tree {root}"));
        };
        entries
            .iter()
            .map(|(address, blob)| {
                let text = self
                    .blob(blob)
                    .ok_or_else(|| format!("missing saved record {blob}"))?;
                Ok((address.clone(), text.to_owned()))
            })
            .collect()
    }

    /// How large a memory the history keeps whole.
    pub const MEMORY_KEPT_BYTES: usize = MEMORY_KEPT;

    /// Whether a change records the memory that is `text`.
    pub fn has_memory(&self, text: &str) -> bool {
        let hash = Hash::of(&Object::Blob(text.to_owned()).encode());
        self.memories.contains_key(&hash)
    }

    /// Whether a specific record already contributed this text, including
    /// a large entry for which the history keeps only the hash.
    pub fn has_entry(&self, address: &str, text: &str) -> bool {
        let hash = Hash::of(&Object::Blob(text.to_owned()).encode());
        self.memories.get(&hash).is_some_and(|ids| {
            ids.iter()
                .any(|id| self.change(id).is_some_and(|c| c.requester == address))
        })
    }

    /// A blob's text, such as a mark's observed state.
    pub fn blob(&self, hash: &Hash) -> Option<&str> {
        match self.objects.get(hash) {
            Some(Object::Blob(text)) => Some(text),
            _ => None,
        }
    }

    /// A borrowed snapshot for bounded readers. Missing objects remain
    /// distinguishable from deliberately empty records.
    pub fn entries(&self, tree: &Hash) -> Option<impl Iterator<Item = (&str, Option<&str>)>> {
        let Object::Tree(entries) = self.objects.get(tree)? else {
            return None;
        };
        Some(
            entries
                .iter()
                .map(|(key, id)| (key.as_str(), self.blob(id))),
        )
    }

    /// The config a tree holds: address → spec.
    pub fn config(&self, tree: &Hash) -> BTreeMap<String, String> {
        let Some(Object::Tree(entries)) = self.objects.get(tree) else {
            return BTreeMap::new();
        };
        entries
            .iter()
            .filter_map(|(address, blob)| match self.objects.get(blob) {
                Some(Object::Blob(spec)) => Some((address.clone(), spec.clone())),
                _ => None,
            })
            .collect()
    }

    /// How the change `hash` changed the config: each document added,
    /// removed or changed, in address order. An intent changes none.
    pub fn differences(&self, hash: &Hash) -> Vec<Difference> {
        let Some(change) = self.change(hash) else {
            return Vec::new();
        };
        let after = self.config(&change.tree);
        let before = change
            .parent
            .and_then(|parent| self.change(&parent))
            .map(|parent| self.config(&parent.tree))
            .unwrap_or_default();
        let mut addresses: Vec<&String> = before.keys().chain(after.keys()).collect();
        addresses.sort();
        addresses.dedup();
        addresses
            .into_iter()
            .filter(|address| before.get(*address) != after.get(*address))
            .map(|address| Difference {
                address: address.clone(),
                before: before.get(address).cloned(),
                after: after.get(address).cloned(),
            })
            .collect()
    }

    /// What a segment starts with to carry on from the change `hash`:
    /// its blobs, its tree and itself, encoded.
    pub fn snapshot(&self, hash: &Hash) -> Vec<Vec<u8>> {
        self.snapshot_objects(hash)
            .into_iter()
            .map(|(_, object)| object.encode())
            .collect()
    }

    /// The exact snapshot in segment order, with its existing addresses.
    /// A live publisher needs the names even when another visible change
    /// already supplies the bytes. A hash-only memory has no body to emit.
    pub fn snapshot_objects(&self, hash: &Hash) -> Vec<(Hash, &Object)> {
        let Some(change) = self.change(hash) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut include = |id: Hash| {
            if let Some(object) = self.objects.get(&id) {
                out.push((id, object));
            }
        };
        for blob in [change.observed, change.memory].into_iter().flatten() {
            include(blob);
        }
        for tree in [change.records, Some(change.tree)].into_iter().flatten() {
            if let Some(Object::Tree(entries)) = self.objects.get(&tree) {
                for blob in entries.values() {
                    include(*blob);
                }
                include(tree);
            }
        }
        include(*hash);
        out
    }
}

#[cfg(test)]
mod tests;

#[cfg(kani)]
mod proofs;
