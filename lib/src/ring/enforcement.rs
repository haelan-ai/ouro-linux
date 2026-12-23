// SPDX-License-Identifier: MPL-2.0

//! Who gets to propose a change?
//!
//! The person who owns the greenhouse and the person at the valve may
//! be different people. The meter can have a perfectly valid credential
//! and still be the wrong meter. Check those facts before looking at a
//! private record's contents or telling anyone its current revision.
//!
//! A host establishes the facts under the same lock it holds through
//! submission. Keep the resulting permission inside that turn. The
//! address, operation and contents travel together once checked.

use super::authority::{self, Claims};

/// A record's declared route. Its spelling has no bearing on the route.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Route {
    /// A participant may report a value.
    Ordinary,
    /// The system publishes this record as part of another decision.
    Managed,
    /// A request or a setting needs the intake that reviews it.
    Intake,
}

/// Why an ordinary writer cannot proceed. None of these answers depends
/// on the proposed contents or on whether a value exists.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Denial {
    /// Only the system can publish this address.
    Managed,
    /// The caller must use the declared intake.
    Intake,
    /// A participant, a current claim or a required grant is missing.
    Authority,
}

/// Resolve the exact collection from the destination itself. Otherwise
/// it would be possible to check the claim for one meter and submit a
/// report to a different collection.
pub trait Destination {
    /// The key used by this host's claim directory.
    type Collection: Clone + Ord;
    /// Derive the subject of the claim from this address.
    fn subject(&self) -> Self::Collection;
}

impl Destination for crate::Address {
    type Collection = String;
    fn subject(&self) -> Self::Collection {
        self.type_name.clone()
    }
}

impl Destination for crate::foundation::record::ScopedAddress {
    type Collection = crate::foundation::record::Collection;
    fn subject(&self) -> Self::Collection {
        self.collection()
    }
}

/// Evidence about a participant at one moment. Build this from the
/// authenticated chain and the current claim, never from a submitted body.
pub struct Writer<K> {
    key: K,
    current: bool,
    owner: bool,
    route: Route,
}

impl<K> Writer<K> {
    /// A service with exclusive writers looks up the holder and generation
    /// in its live directory. A vacant collection has no authorized writer.
    pub fn claimed<W: Clone + Eq>(
        claims: &Claims<K::Collection, W>,
        key: K,
        participant: &W,
        generation: Option<u64>,
        current: bool,
        route: Route,
    ) -> Self
    where
        K: Destination,
    {
        let collection = key.subject();
        Self::new(
            key,
            current,
            generation.is_some_and(|turn| claims.current(&collection, participant, turn)),
            route,
        )
    }

    pub(crate) fn new(key: K, current: bool, owner: bool, route: Route) -> Self {
        Self {
            key,
            current,
            owner,
            route,
        }
    }

    /// A direct writer's current claim is its grant to publish. There
    /// are no other participants in this call.
    pub fn direct(self) -> Result<Authorized<K>, Denial> {
        let grant = self.owner;
        self.authorize([grant])
    }

    /// Authentication and ownership alone never substitute for another
    /// participant's permission. An empty chain always fails.
    pub fn authorize(
        self,
        grants: impl IntoIterator<Item = bool>,
    ) -> Result<Authorized<K>, Denial> {
        match self.route {
            Route::Managed => Err(Denial::Managed),
            Route::Intake => Err(Denial::Intake),
            Route::Ordinary
                if self.current && self.owner && authority::permits(grants, |yes| yes) =>
            {
                Ok(Authorized { key: self.key })
            }
            Route::Ordinary => Err(Denial::Authority),
        }
    }
}

/// A single use of an address. Authorization precedes validation so that
/// even a malformed report from a stranger cannot reveal the schema.
#[derive(Debug)]
pub struct Authorized<K> {
    pub(crate) key: K,
}

impl<K> Authorized<K> {
    /// The host knows the representation. The Ring supplies the address,
    /// runs the check once and binds the resulting value to it.
    pub fn validate<T, E>(
        self,
        check: impl FnOnce(&K) -> Result<T, E>,
    ) -> Result<Checked<K, T>, E> {
        let value = check(&self.key)?;
        Ok(Checked {
            key: self.key,
            value,
        })
    }
}

/// An accepted body cannot be detached from its address and replaced
/// with another body at submission.
pub struct Checked<K, T> {
    pub(crate) key: K,
    pub(crate) value: T,
}

/// Work done by the system itself. Each reason allows only its own
/// operations. A receipt's human-readable label cannot select a reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    /// Publish or retire a description.
    Publication,
    /// Replace a reviewed set of settings.
    Configuration,
    /// Create a request with a reserved result.
    Request,
    /// Withdraw an expired request and any answer it still owns.
    Expiry,
    /// Restore a collection at previously unused addresses.
    Recovery,
    /// Consume a secret once.
    Fetch,
    /// Retire a departing writer's records.
    Release,
    /// Publish or clear a condition.
    Judgment,
}

use crate::engine::records::{Expect, Mutation};

impl Service {
    // The Engine asks this question inside submit, before looking up a
    // revision. A restore cannot replace a live row. A fetch cannot write.
    pub(crate) fn permits<R, H>(self, change: &Mutation<R, H>, judgment: bool) -> bool {
        use Mutation::{Withdraw, Write};
        if judgment != (self == Self::Judgment) {
            return false;
        }
        matches!(
            (self, change),
            (
                Self::Recovery,
                Write {
                    expected: Expect::Unseen,
                    ..
                }
            ) | (
                Self::Request,
                Write {
                    expected: Expect::Vacant,
                    ..
                }
            ) | (
                Self::Configuration | Self::Publication | Self::Judgment,
                Write {
                    expected: Expect::Report,
                    ..
                }
            ) | (
                Self::Configuration
                    | Self::Publication
                    | Self::Judgment
                    | Self::Release
                    | Self::Expiry
                    | Self::Fetch,
                Withdraw(..)
            )
        )
    }
}

/// A pending obligation binds a named task to one participant and the
/// exact revision seen by that participant.
pub struct Cleanup<K, H> {
    pub(crate) key: K,
    pub(crate) holder: H,
    pub(crate) version: u64,
    pub(crate) label: String,
}

/// A request or a setting cannot be held open. A result is an observed
/// record in its own right and can have outstanding work at withdrawal.
pub fn cleanup<K, H>(
    key: K,
    holder: H,
    version: u64,
    label: &str,
    current: bool,
    eligible: bool,
) -> Option<Cleanup<K, H>> {
    (current && eligible && !label.is_empty() && !label.chars().any(char::is_control)).then(|| {
        Cleanup {
            key,
            holder,
            version,
            label: label.into(),
        }
    })
}

/// Only an ordinary described report may opt in to durable storage.
/// Settings, secrets, requests and definitions have separate lifetimes.
pub fn can_persist(described: bool, definition: bool, secret: bool, intake: bool) -> bool {
    described && !definition && !secret && !intake
}

/// The reason a judgment was refused.
pub enum ConditionDenial {
    /// The participant has no current claim here.
    Authority,
    /// The system itself judges this condition.
    Reserved,
    /// The namespace does not describe this condition.
    Undeclared,
}

/// A participant can judge only declared conditions in a namespace in
/// which it still has a claim. The Engine keeps its own conclusions.
pub fn condition(
    current: bool,
    claimed: bool,
    reserved: bool,
    declared: bool,
) -> Result<(), ConditionDenial> {
    if !current || !claimed {
        Err(ConditionDenial::Authority)
    } else if reserved {
        Err(ConditionDenial::Reserved)
    } else if !declared {
        Err(ConditionDenial::Undeclared)
    } else {
        Ok(())
    }
}

/// A claim can be renewed while its records live. Changing their
/// behavior requires retiring those records and the existing claim first.
pub fn retains<T: Eq>(in_use: bool, previous: Option<T>, next: T) -> bool {
    !in_use || previous.is_none_or(|existing| existing == next)
}
