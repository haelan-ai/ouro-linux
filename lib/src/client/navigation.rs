// SPDX-License-Identifier: MPL-2.0

//! Start at one record. Follow its outgoing links or ask which records
//! point back to it. The answers come from one reader's [View]. A hidden
//! link cannot add a row, fill a page or suggest a next step.
//!
//! [Ring::navigation](crate::Ring::navigation) also lets that reader ask
//! about earlier decisions. A saved [View] has no access to the journal.
use crate::{Address, Client, Reading, Ring, View, standard};
use std::borrow::Cow;
use std::iter::Peekable;
use std::num::NonZeroUsize;

pub mod hosted;
mod index;
use index::Index;

/// The meaning of one disclosed relationship. Two fields can point at
/// the same record for entirely different reasons.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Relation {
    /// The destination belongs to the system at the source.
    Member,
    /// A named reference inside the source. Its label is field data.
    Reference(String),
}

/// One directed link. Reading it backwards preserves the original
/// direction, field and label. It confers no authority on either end.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Link {
    /// The record that declared the relationship.
    pub source: Address,
    /// The source field containing it.
    pub field: String,
    /// Membership or a labeled reference.
    pub relation: Relation,
    /// The record named by that field.
    pub target: Address,
}

/// The decision that affected this address. These describe admitted
/// effects, including changes to cleanup obligations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    /// A definition or schema was published.
    Publish,
    /// An ownership record changed.
    Ownership,
    /// A report or setting was installed.
    Write,
    /// A configuration included this record.
    Configure,
    /// An operation was requested.
    Ask,
    /// A writer answered a request.
    Answer,
    /// A record was restored from an approved checkpoint.
    Recover,
    /// A participant registered a cleanup obligation.
    Hold,
    /// A participant completed a cleanup obligation.
    Finish,
    /// Live use ended.
    Withdraw,
    /// The stored record was removed.
    Remove,
}

/// One address's share of an accepted change. Neither other batch entries
/// nor a position in the private journal accompany the answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    /// The operation that affected this address.
    pub action: Action,
    /// The authenticated participants, or the measured release.
    pub cause: crate::Cause,
    /// For an answer, the admitted request that caused it, if the reader
    /// may follow the link and inspect and track both live endpoints.
    pub request: Option<Address>,
    /// The value in a write proposal, filtered for this reader today.
    /// A lifecycle change, recovery or generated record can have no body
    /// in the proposal. A missing body is distinct from a reading with
    /// no disclosed fields.
    pub reading: Option<Reading>,
}

/// A continuation bound to one question and one snapshot. Keep this
/// iterator to resume it. Dropping it abandons the rest of the answer.
pub struct Rows<I: Iterator>(Peekable<I>);

impl<I: Iterator> Rows<I> {
    fn new(rows: I) -> Self {
        Self(rows.peekable())
    }

    /// Read up to this many more rows. A nonzero limit guarantees progress.
    pub fn page(&mut self, limit: NonZeroUsize) -> Vec<I::Item> {
        self.by_ref().take(limit.get()).collect()
    }

    /// Another disclosed row exists. Looking ahead never consumes it.
    pub fn has_more(&mut self) -> bool {
        self.0.peek().is_some()
    }
}

impl<I: Iterator> Iterator for Rows<I> {
    type Item = I::Item;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }
}

/// One read-only investigation. A live investigation holds a private
/// [Ring] for history queries. End its borrow before submitting a proposal,
/// which is judged afresh. A saved view has no journal to consult.
///
/// ```compile_fail
/// fn overwrite(nav: &ouro::Navigation<'_>, change: ouro::Change) {
///     nav.apply(change);
/// }
/// ```
pub struct Navigation<'a, H = Ring<'a>> {
    view: Cow<'a, View>,
    index: std::sync::OnceLock<Index>,
    archive: H,
}

impl View {
    /// Navigate this saved view. A restricted view cannot lead outside itself.
    ///
    /// ```compile_fail
    /// fn audit(snapshot: &ouro::View, key: &ouro::Address) {
    ///     snapshot.navigation().history(key);
    /// }
    /// ```
    pub fn navigation(&self) -> Navigation<'_, ()> {
        Navigation::new(Cow::Borrowed(self), ())
    }
}

impl Client<View> {
    /// Follow the same snapshot that answers this client's record queries.
    pub fn navigation(&self) -> Navigation<'_, ()> {
        self.source.navigation()
    }
}

impl<'a, H> Navigation<'a, H> {
    fn new(view: Cow<'a, View>, archive: H) -> Self {
        Self {
            view,
            index: Default::default(),
            archive,
        }
    }

    /// Read one live record. Hidden and missing records give the same answer.
    pub fn get(&self, key: &Address) -> Option<&Reading> {
        self.view.get(key)
    }

    /// Read the published schema for an exact type. A schema is itself a
    /// record. Its description and bindings have their own disclosure rules.
    pub fn describe(&self, type_name: &str) -> Option<&Reading> {
        self.get(&Address::new(standard::SCHEMA, type_name))
    }

    fn index(&self) -> &Index {
        self.index.get_or_init(|| Index::new(&self.view))
    }

    /// All outgoing links in field order, then label or member order.
    pub fn links(&self, key: &Address) -> Rows<impl Iterator<Item = &Link>> {
        Rows::new(self.index().outgoing(key))
    }

    /// All incoming links in source order. Repeated targets retain every
    /// distinct field and label, including membership.
    pub fn references(&self, key: &Address) -> Rows<impl Iterator<Item = &Link>> {
        Rows::new(self.index().incoming(key))
    }

    /// Only direct membership links. For recursive traversal, use
    /// [View::below]. A named reference never adds a member.
    pub fn members(&self, key: &Address) -> Rows<impl Iterator<Item = &Link>> {
        Rows::new(
            self.links(key)
                .filter(|link| link.relation == Relation::Member),
        )
    }
}

impl<'a> Navigation<'a> {
    // Derive both answers from one Ring. A caller cannot pair a saved
    // view with another participant's rights or a different Engine.
    pub(crate) fn live(ring: Ring<'a>) -> Self {
        Self::new(Cow::Owned(ring.view()), ring)
    }

    /// Accepted changes to this address, newest first. An unknown address
    /// and a reader lacking history access both yield no rows.
    pub fn history<'s>(&'s self, key: &'s Address) -> Rows<impl Iterator<Item = Entry> + 's> {
        Rows::new(self.archive.entries(key))
    }

    /// The decision that supplied the current value. A cleanup obligation
    /// can be newer than that value. No live value means no current cause.
    pub fn why(&self, key: &Address) -> Option<Entry> {
        self.get(key)?;
        self.history(key).find(|entry| {
            !matches!(
                entry.action,
                Action::Hold | Action::Finish | Action::Withdraw | Action::Remove
            )
        })
    }
}
