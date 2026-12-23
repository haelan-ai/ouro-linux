// SPDX-License-Identifier: MPL-2.0

//! A grant names an operation and its target. The Engine keeps exact
//! rights. A host with scoped grants can resolve them against the target
//! and its declared behavior using the permission module.
use crate::ring::Ring;
use crate::{Address, Key, Schema};

/// A link and its two endpoints have independent disclosure grants.
/// Operate replaces the entire record at exactly one address.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Right {
    /// Compete for exclusive ownership of one declared collection.
    Claim(String),
    /// Publish exactly one edition. This grants no read or record write.
    Publish(Key),
    /// Discover the existence of one record.
    See(Address),
    /// Read the ordinary fields of a visible record.
    Inspect(Address),
    /// Inspect a sensitive counter on a visible, inspectable record.
    Sensitive(Address, String),
    /// Read a membership or reference. Publishing ordinary links requires a
    /// write grant on the source and visibility of the destination.
    Link(Address, Address),
    /// Create or replace the full contents at this address.
    Operate(Address),
    /// With visibility, inspect revision, freshness and cleanup progress.
    Track(Address),
    /// With visibility, read the accepted history of this address, including
    /// the names of the participants. Contents still need their own grants.
    History(Address),
    /// With visibility, tracking and operation authority, withdraw and remove this record.
    Remove(Address),
    /// With visibility and tracking, register and complete one's own cleanup obligation.
    Finalize(Address),
}

impl Ring<'_> {
    // Check the right before placing it in anyone's hands. Discovery and
    // inspection may be arranged before data arrives. Claims and operations
    // require a known collection with an appropriate policy.
    pub(in crate::ring) fn valid_grant(&self, right: &Right) -> bool {
        match right {
            Right::Claim(collection) => self
                .state
                .language
                .schema(collection)
                .is_some_and(Schema::requires_claim),
            Right::Publish(k) => k.valid() && !self.state.release_publishers.contains(&k.namespace),
            Right::See(a) | Right::Inspect(a) | Right::History(a) => a.valid(),
            Right::Sensitive(a, name) => {
                a.valid()
                    && self
                        .state
                        .language
                        .schema(&a.type_name)
                        .is_some_and(|s| s.sensitive(name))
            }
            Right::Link(a, b) => a.valid() && b.valid(),
            Right::Operate(a) | Right::Track(a) | Right::Remove(a) | Right::Finalize(a) => {
                a.valid() && self.state.writable(a)
            }
        }
    }
}
