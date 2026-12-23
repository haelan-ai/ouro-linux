// SPDX-License-Identifier: MPL-2.0

//! One running system, one ordered history.
//!
//! Begin at [Engine::apply] for a system with its own credentials or
//! [Engine::transact] for a service that authenticates its callers. Both
//! enter Engine::submit in live.rs. Only the Engine can borrow the
//! decision state exclusively, install the result and issue its receipt.
//!
//! [Engine::launch] verifies the proposed composition before returning
//! a system with a steward. [Engine::hosted] gives an already trusted
//! service an empty inventory. It cannot issue a steward credential.
pub mod admission;
mod bootstrap;
mod encoding;
pub mod hosted;
mod lifecycle;
mod live;
mod native;
mod ownership;
pub mod publication;
pub mod records;
pub mod recovery;
mod release;
pub mod request;
pub mod upgrade;

pub use lifecycle::{Phase, Status, Version};
pub use ownership::{Claim, Writer};
pub use release::{Launch, Release, VerifiedRelease};

use crate::ring::authority::{Credential, Directory};
use crate::{Address, Change, Foundation, Record, Refusal, Right, Ring};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The name helps a reader follow the history. The private credential
/// proves which enrollment is asking. Equal names in two engines never match.
///
/// ```compile_fail
/// let forged = ouro::Identity(std::sync::Arc::from("steward"));
/// ```
///
/// Even a real credential from a directory you control cannot be
/// packaged as an Engine identity. Only enrollment can do that.
///
/// ```compile_fail,E0451
/// let mut private = ouro::ring::authority::Directory::default();
/// let credential = private.enroll("steward", ()).unwrap();
/// let forged = ouro::Identity { name: "steward".into(), credential };
/// ```
#[derive(Debug)]
pub struct Identity {
    name: String,
    credential: Credential,
}

impl Identity {
    /// The enrolled name, suitable for a grant or an audit entry.
    pub fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Origin<'a> {
    /// A proposal from the trusted startup sequence.
    Release,
    Recovery([&'a Identity; 2], &'a Writer, &'a [u8]),
    Call(&'a [&'a Identity], Option<&'a Writer>),
}

pub(crate) struct Principal {
    steward: bool,
    pub(crate) grants: BTreeSet<Right>,
}

/// Unrecognized credentials occupy their position in the chain without
/// attributing the attempt to a principal they failed to authenticate as.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Cause {
    /// A proposal from the trusted startup sequence.
    Release,
    /// Names in call order. A missing name marks an unrecognized
    /// participant. The journal cannot replay a working credential.
    Call(Vec<Option<String>>),
}

/// Capabilities leave the Engine only as the result of successful admission.
#[derive(Debug)]
pub enum Outcome {
    /// The proposal took effect without issuing a credential.
    Applied,
    /// The unique credential issued at enrollment.
    Enrolled(Identity),
    /// Proof of the current writer generation.
    Claimed(Writer),
}

/// The event at position n was judged against the prefix ending just before n.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Event {
    /// Engine time after the decision. A refused advance leaves it unchanged.
    pub tick: u64,
    /// Previously live reports that expired during this clock advance.
    pub expired: Vec<Address>,
    /// Who submitted this proposal.
    pub cause: Cause,
    /// The presented claim, including on a refused write. This carries no authority.
    pub claim: Option<Claim>,
    /// The exact proposal, including the selected route if given.
    pub change: Change,
    /// The recorded outcome of admission.
    pub decision: Result<(), Refusal>,
}

// Keep journal positions private. A reader can establish continuity
// without learning how many unrelated events occurred between reports.
#[derive(Clone, Copy)]
pub(crate) struct Revision {
    pub(crate) event: usize,
    pub(crate) previous: Option<usize>,
    generation: Option<u64>,
}

// The catalog answers which records are meaningful. The records answer what the
// system currently says. The journal explains how it got there. A submission
// changes these together under one exclusive borrow.
/// The private state of a system using Foundation values and Engine credentials.
/// Only a verified launch produces a running Engine over this state.
pub struct State {
    pub(crate) instance: Arc<()>,
    pub(crate) release_publishers: BTreeSet<String>,
    pub(crate) language: Foundation,
    pub(crate) records: records::Records<Record, String>,
    pub(crate) requests: BTreeMap<Address, request::Request<Address, String, u64>>,
    pub(crate) principals: Directory<String, Principal>,
    protected: BTreeSet<Address>,
    pub(crate) revisions: BTreeMap<Address, Revision>,
    pub(crate) now: u64,
    history: Vec<Event>,
    // One decision can install several records. Index the effects by their
    // actual address so a reader never has to search unrelated proposals.
    by_address: BTreeMap<Address, Vec<usize>>,
}

impl State {
    // Called only while installing an admitted plan, immediately before
    // the Engine appends its event. Even a restored record whose bytes
    // never enter the audit log has a cause at this exact position.
    fn index_change(&mut self, address: &Address) {
        self.by_address
            .entry(address.clone())
            .or_default()
            .push(self.history.len());
    }

    pub(crate) fn historical_addresses(&self) -> impl Iterator<Item = &Address> {
        self.by_address.keys()
    }

    pub(crate) fn changes(&self, address: &Address) -> impl Iterator<Item = &Event> {
        self.by_address
            .get(address)
            .into_iter()
            .flatten()
            .rev()
            .map(|&position| &self.history[position])
    }

    // A second checkpoint from another moment could fill holes in an
    // already selected collection. Even a valid empty checkpoint counts.
    pub(crate) fn selected(&self, collection: &str) -> Option<[u8; 32]> {
        self.history.iter().find_map(|event| match &event.change {
            Change::Recover {
                collection: name,
                expected,
                ..
            } if name == collection && event.decision.is_ok() => Some(*expected),
            _ => None,
        })
    }

    pub(crate) fn principal(&self, identity: &Identity) -> Option<&Principal> {
        self.principals
            .authenticate(&identity.name, identity.credential)
    }

    pub(crate) fn governs(&self, origin: Origin<'_>) -> bool {
        match origin {
            Origin::Release => true,
            Origin::Call([id], None) => self.principal(id).is_some_and(|p| p.steward),
            Origin::Call(..) | Origin::Recovery(..) => false,
        }
    }

    pub(crate) fn writable(&self, address: &Address) -> bool {
        self.language.writable(address) && !self.protected.contains(address)
    }
}

/// A running system. Both Foundation values and a host's encoded records
/// pass through one ordered decision under exclusive access.
///
/// ```compile_fail
/// fn bypass(engine: &mut ouro::Engine) {
///     engine.state.records.clear();
/// }
/// ```
pub struct Engine<S = State> {
    state: S,
    // One-based positions survive eviction from a host's diagnostic window.
    sequence: u64,
}

impl Engine {
    // Begin here for a read. The immutable borrow prevents a concurrent change
    // until the caller takes a detached view or finishes querying.
    /// The current decision context. A saved view cannot authorize a write.
    pub fn ring<'a>(&'a self, chain: &'a [&'a Identity]) -> Ring<'a> {
        Ring::new(&self.state, Origin::Call(chain, None))
    }

    /// Apply one proposal. Enrollment and claims can issue capabilities.
    /// A refusal leaves the prior data intact and adds a private event.
    pub fn apply(&mut self, chain: &[&Identity], change: Change) -> Result<Outcome, Refusal> {
        self.submit(Origin::Call(chain, None), change)
    }

    /// Issue a credential with no record grants. Only the steward may enroll a principal.
    pub fn enroll(&mut self, steward: &Identity, name: &str) -> Result<Identity, Refusal> {
        match self.apply(&[steward], Change::Enroll(name.into()))? {
            Outcome::Enrolled(id) => Ok(id),
            _ => unreachable!("enrollment issues a credential"),
        }
    }

    /// Audit includes refused proposals and hidden links. Its order, size
    /// and contents are available only to the bootstrap steward.
    pub fn history(&self, steward: &Identity) -> Option<&[Event]> {
        self.state
            .governs(Origin::Call(&[steward], None))
            .then_some(&self.state.history)
    }
}
