// SPDX-License-Identifier: MPL-2.0

//! A host supplies the evidence for a reader's grants. Apply the same
//! implications wherever a record is observed, including derived answers.
//! None of these decisions can be presented as permission to change a record.

use crate::{Behavior, ring::authority::permission};

/// A host resolves generated schemas and series to their subject before
/// asking for a decision. Display names cannot add a permission.
#[derive(Clone, Copy)]
pub enum Subject<'a> {
    /// A namespace describes a group and has no record kind of its own.
    Namespace(&'a str),
    /// An operation may be discoverable even when its inputs are private.
    Schema(&'a str, Behavior),
    /// An ordinary read includes the revision of the value.
    Value(&'a str, Behavior),
}

/// Evidence for a single reader, resolved at one snapshot. Only the
/// primary participant can own the target. A delegate retains its own
/// restrictions even when it asks an owner to act on its behalf.
pub struct Reader<'a> {
    /// The host rechecked all records behind these grants.
    pub current: bool,
    /// This program has a current entitlement to its own reports.
    pub owns: bool,
    /// Grants presented by the primary participant.
    pub primary: &'a [String],
    /// Additional restrictions, one set per delegate.
    pub limits: &'a [Vec<String>],
}

impl Reader<'_> {
    /// Everyone must agree on the same operation. Permission to read, or
    /// to request a check, can disclose its schema without disclosing any
    /// requests.
    pub fn access(&self, subject: Subject<'_>) -> Disclosure {
        if !self.current {
            return Disclosure::default();
        }
        let allows = |check: &dyn Fn(&[String]) -> bool| {
            permission::delegated(self.primary, self.owns, self.limits, check)
        };
        let (name, behavior) = match subject {
            Subject::Namespace(ns) => {
                let read = allows(&|grants| permission::may_read_namespace(grants, ns));
                return Disclosure::new(read, read, read);
            }
            Subject::Schema(name, behavior) | Subject::Value(name, behavior) => (name, behavior),
        };
        let may = |letter| allows(&|grants| permission::may(grants, letter, name, behavior));
        let read = match subject {
            // A writer needs the description of the observations it must
            // produce even on a call whose delegate cannot read values.
            Subject::Schema(..) if self.owns && behavior == Behavior::Observation => true,
            // A reader learns what can be requested, by the same reach as
            // an observation. The requests themselves have no read letter.
            Subject::Schema(..) if behavior == Behavior::Request => {
                may('x')
                    || allows(&|grants| permission::may(grants, 'r', name, Behavior::Observation))
            }
            Subject::Schema(..) => permission::letters(behavior).iter().copied().any(may),
            _ => may('r'),
        };
        let see = read || permission::letters(behavior).iter().copied().any(may);
        Disclosure::new(see, read, read)
    }
}

/// The information one reader may obtain at one address, now.
///
/// A person may know a tray exists without being able to read its note.
/// They may be allowed to follow the note's revisions independently of
/// reading its contents. Both require permission to see the address.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Disclosure {
    visible: bool,
    inspect: bool,
    track: bool,
}

impl Disclosure {
    /// Evaluate the three grants together. A hidden address discloses nothing.
    pub fn new(see: bool, inspect: bool, track: bool) -> Self {
        Self {
            visible: see,
            inspect: see && inspect,
            track: see && track,
        }
    }

    /// May the reader discover this address?
    pub fn visible(self) -> bool {
        self.visible
    }

    /// May the reader inspect ordinary contents?
    pub fn inspects(self) -> bool {
        self.inspect
    }

    /// May the reader learn about activity, including identical reports?
    pub fn tracks(self) -> bool {
        self.track
    }

    /// Sensitive contents require a separate grant in addition to inspection.
    pub fn field(self, sensitive: bool, reveal: bool) -> bool {
        self.inspect && (!sensitive || reveal)
    }

    /// Membership describes navigation, which can be granted without
    /// inspection. A private membership still requires its field grant.
    pub fn membership(self, sensitive: bool, reveal: bool) -> bool {
        self.visible && (!sensitive || reveal)
    }

    /// A membership link requires visibility of both ends and the link.
    /// For a reference inside a field, check that field as well.
    pub fn link(self, target_visible: bool, permitted: bool) -> bool {
        self.visible && target_visible && permitted
    }
}

/// Compare two *disclosed* values. Project before comparing. A hidden
/// change then produces no update, including no gap in a public sequence.
/// Loss carries no new information about the underlying record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Difference<T> {
    /// The reader can now see a value.
    Appeared(T),
    /// The reader can see a different value.
    Changed(T),
    /// Forget the previous value. Removal and lost visibility look alike.
    Lost,
}

impl<T: PartialEq> Difference<T> {
    /// `None` means silence, even if the underlying record changed.
    pub fn between(previous: Option<&T>, current: Option<T>) -> Option<Self> {
        match (previous, current) {
            (None, None) => None,
            (Some(_), None) => Some(Self::Lost),
            (None, Some(value)) => Some(Self::Appeared(value)),
            (Some(old), Some(value)) if *old != value => Some(Self::Changed(value)),
            (Some(_), Some(_)) => None,
        }
    }
}
