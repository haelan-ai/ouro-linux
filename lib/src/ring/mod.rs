// SPDX-License-Identifier: MPL-2.0

//! The Ring judges proposals using the records and permissions in force
//! before the change. A proposal cannot supply its own permission.
//!
//! Start at Ring::admit for the complete decision. A grant answers whether someone
//! may ask. Ownership tells us who may supply the next report. A schema tells us
//! what the report must contain. A write can satisfy any two of these requirements
//! and still fail the third.
mod admission;
pub mod authority;
pub mod disclosure;
pub mod enforcement;
mod evidence;
mod history;
mod lifecycle;
mod measurement;
pub(crate) mod mutation;
mod observation;
mod ownership;
mod recovery;
mod request;
pub(crate) mod sha256;

use crate::engine::{Claim, Origin, State, Version};
use crate::foundation::{Publication, identifier};
use crate::{Address, Definition, Key, Record, Schema};
pub use disclosure::{Reading, View};
use lifecycle::Condition;
pub use measurement::VerifiedImage;
pub use observation::{Notice, Watch};
pub use request::LocalReceipt;

pub use authority::Right;

/// A proposal is data. The Engine decides whether it may take effect.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Change {
    /// Write all supplied settings together. Omitted settings stay as they are.
    Configure(Vec<Record>),
    /// Ask for a single operation with its own unique address.
    Ask(Record),
    /// A writer reports progress or a terminal answer to this exact request.
    Answer {
        /// The original request address.
        request: Address,
        /// The separately authorized result record.
        report: Record,
        /// The meaning of this report in the request lifecycle.
        reply: crate::Reply,
    },
    /// Audit evidence of a recovery. Replaying these public facts cannot
    /// supply the live credentials or bytes required by [crate::Engine::recover].
    Recover {
        /// The claimed collection.
        collection: String,
        /// The fingerprint the steward approved.
        expected: [u8; 32],
        /// The fingerprint computed over the submitted bytes.
        received: [u8; 32],
    },
    /// Request the next writer generation for one vacant collection.
    Claim(String),
    /// The incumbent voluntarily gives up the current generation.
    Relinquish(String),
    /// Publish a complete library in dependency order, or leave it all unchanged.
    Publish(Vec<Definition>),
    /// Publish a new schema. Existing types cannot be redefined.
    Define(Schema),
    /// Register a name and issue a credential bound to this Engine.
    Enroll(String),
    /// Give a registered principal an exact right.
    Grant(String, Right),
    /// Withdraw a right for subsequent requests. Repeated withdrawal is harmless.
    Revoke(String, Right),
    /// Advance the trusted clock to this absolute tick. Only the steward may do so.
    Advance(u64),
    /// Register the caller's cleanup obligation before withdrawal.
    Hold(Version),
    /// Mark the caller's own cleanup complete after withdrawal.
    Finish(Version),
    /// Stop live use and freeze this record for cleanup.
    Withdraw(Version),
    /// Remove a withdrawn record after all holders finish. History survives.
    Remove(Version),
    /// Create if vacant or replace a specific revision. Supply every required field.
    Edit {
        /// The proposed record, including its address.
        record: Record,
        /// None requires vacancy. Some requires an exact match.
        expected: Option<Version>,
        /// Optional visible path to the target, checked again at admission.
        via: Option<Address>,
    },
    /// Submit an unconditional report where the schema permits it.
    Put {
        /// The destination and all proposed fields.
        record: Record,
        /// When present, require a visible path from this root to the destination.
        via: Option<Address>,
    },
}

impl Change {
    /// Create only at a vacant address. Requires See, Track and Operate.
    pub fn create(record: Record) -> Self {
        Self::Edit {
            record,
            expected: None,
            via: None,
        }
    }

    /// Replace the version obtained from [Ring::status]. Requires See, Track and Operate.
    pub fn replace(expected: Version, record: Record) -> Self {
        Self::Edit {
            record,
            expected: Some(expected),
            via: None,
        }
    }

    /// Address a record directly. Visibility and operation have separate grants.
    pub fn put(record: Record) -> Self {
        Self::Put { record, via: None }
    }

    /// Select a target through a visible path. Its own write grant is still required.
    pub fn through(root: Address, record: Record) -> Self {
        Self::Put {
            record,
            via: Some(root),
        }
    }
}

/// Why the Engine declined a proposal or an image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// The supplied bytes did not match the expected image digest.
    ImageMismatch,
    /// The proposed composition did not match the host's approved digest.
    ReleaseMismatch,
    /// The credentials or route were insufficient.
    Denied,
    /// The proposed type was already defined or its schema was malformed.
    InvalidDefinition,
    /// The fields or membership references were invalid.
    InvalidRecord,
    /// The enrollment name was invalid or already in use.
    InvalidPrincipal,
    /// The principal, address or requested authority was invalid.
    InvalidGrant,
    /// The required vacancy, version or lifecycle phase no longer holds.
    Conflict,
    /// This record still has outstanding cleanup obligations.
    Pending,
    /// The requested clock value or deadline is invalid.
    InvalidTime,
}

/// The only constructor lives in this module. This value never leaves the
/// synchronous transition that asked for it.
pub(crate) struct Admitted(Effect);

/// The Engine consumes a checked effect. A language change always
/// carries the validated catalog and the records that describe it.
pub(crate) enum Effect {
    Publish(Publication),
    Enroll {
        name: String,
        steward: bool,
    },
    Grant(String, Right),
    Revoke(String, Right, Option<Record>),
    Ownership(Claim, Record),
    Put {
        admitted: crate::engine::records::Admitted<Record, String>,
        protected: bool,
    },
    Configuration(Vec<crate::engine::records::Admitted<Record, String>>),
    Request {
        key: Address,
        reservation: crate::engine::request::Request<Address, String, u64>,
        row: crate::engine::records::Admitted<Record, String>,
    },
    Recovery(Vec<crate::engine::records::Admitted<Record, String>>),
    Lifecycle(crate::engine::records::Admitted<Record, String>),
    Advance(u64),
}

impl Admitted {
    pub(crate) fn consume(self) -> Effect {
        self.0
    }
}

/// A read-only decision against a single snapshot. The Engine owns the
/// snapshot for the entire borrow. See `proofs/Ring/Disclosure.lean`.
pub struct Ring<'a> {
    state: &'a State,
    origin: Origin<'a>,
}

impl<'a> Ring<'a> {
    pub(crate) fn new(state: &'a State, origin: Origin<'a>) -> Self {
        Self { state, origin }
    }

    // Each credential represents a participant in this request. A caller acting
    // through a more powerful delegate must still possess the requested right.
    // Reject the empty chain explicitly because all() over zero elements would
    // otherwise succeed.
    fn holds(&self, right: &Right) -> bool {
        let Origin::Call(chain, _) = self.origin else {
            return false;
        };
        authority::permits(chain.iter(), |id| {
            self.state
                .principal(id)
                .is_some_and(|p| p.grants.contains(right))
        })
    }

    /// Can this chain use this exact grant? A route additionally needs a
    /// visible path. Schema and content checks still apply at submission.
    pub fn may_operate(&self, target: &Address, via: Option<&Address>) -> bool {
        self.authorize(target, via, enforcement::Route::Ordinary)
            .is_ok()
    }

    fn authorize<'k>(
        &self,
        address: &'k Address,
        via: Option<&Address>,
        route: enforcement::Route,
    ) -> Result<enforcement::Authorized<&'k Address>, Refusal> {
        let Origin::Call(chain, _) = self.origin else {
            return Err(Refusal::Denied);
        };
        let right = Right::Operate(address.clone());
        let grants = chain.iter().map(|id| {
            self.state
                .principal(id)
                .is_some_and(|p| p.grants.contains(&right))
        });
        let writer = enforcement::Writer::new(
            address,
            chain
                .last()
                .is_some_and(|id| self.state.principal(id).is_some()),
            self.owns_if_required(address),
            route,
        );
        let allowed = writer.authorize(grants).map_err(|_| Refusal::Denied)?;
        if via.is_some_and(|root| self.view().below(root).get(address).is_none()) {
            return Err(Refusal::Denied);
        }
        Ok(allowed)
    }

    fn check_write(&self, record: &Record, via: Option<&Address>) -> Result<(), Refusal> {
        let address = &record.address;
        // Only the sealed startup can populate the first system records.
        // Both paths validate the body after deciding who can supply it.
        let validate = || {
            self.state
                .language
                .accepts(record)
                .then_some(())
                .ok_or(Refusal::InvalidRecord)
        };
        if matches!(self.origin, Origin::Release) {
            if self.state.records.contains_key(address) {
                return Err(Refusal::Denied);
            }
            validate()?;
        } else {
            let route = if self.state.writable(address) {
                enforcement::Route::Ordinary
            } else {
                enforcement::Route::Managed
            };
            self.authorize(address, via, route)?
                .validate(|_| validate())?;
        }
        // 3. Every link must have a live destination. Check permission to see that
        // destination before disclosing whether it exists.
        for to in record.links() {
            let may_link = matches!(self.origin, Origin::Release)
                || self.holds(&Right::See(to.clone()))
                    && self.holds(&Right::Link(address.clone(), to.clone()));
            if !may_link {
                return Err(Refusal::Denied);
            }
            if !self.state.current(to) {
                return Err(Refusal::InvalidRecord);
            }
        }
        Ok(())
    }

    // There can be several steps between a field and its meaning. Reading the
    // final unit alone cannot justify following a hidden intermediate reference.
    fn understands(&self, key: &Key) -> bool {
        self.state.language.visible(
            key,
            |key| self.reads(&key.address()),
            |from, to| self.holds(&Right::Link(from.address(), to.address())),
        )
    }

    fn reads(&self, key: &Address) -> bool {
        self.disclosure(key).inspects()
    }

    fn publish(&self, items: &[Definition]) -> Result<Publication, Refusal> {
        if !matches!(self.origin, Origin::Release) {
            if items
                .iter()
                .any(|item| !self.holds(&Right::Publish(item.key.clone())))
            {
                return Err(Refusal::Denied);
            }
            // Entries within the proposed batch are supplied by the caller.
            // Every external reference must be readable all the way to its roots.
            let local: std::collections::BTreeSet<_> = items.iter().map(|d| &d.key).collect();
            if items
                .iter()
                .flat_map(|d| &d.uses)
                .any(|k| !local.contains(k) && !self.understands(k))
            {
                return Err(Refusal::InvalidDefinition);
            }
        }
        self.state
            .language
            .publish(items)
            .ok_or(Refusal::InvalidDefinition)
    }

    // This is the one decision point for all changes. Handle the operations with
    // their own grants first, then require administrative authority for the rest.
    // Each branch constructs data describing the permitted effect. Nothing here
    // mutates the borrowed state.
    pub(crate) fn admit(&self, change: &Change) -> Result<Admitted, Refusal> {
        let release = matches!(self.origin, Origin::Release);
        if matches!(self.origin, Origin::Call(_, Some(_)))
            && !matches!(
                change,
                Change::Answer { .. }
                    | Change::Configure(_)
                    | Change::Put { .. }
                    | Change::Edit { .. }
                    | Change::Withdraw(_)
                    | Change::Remove(_)
                    | Change::Relinquish(_)
            )
        {
            return Err(Refusal::Denied);
        }
        let effect = match change {
            Change::Configure(settings) => self.configure(settings)?,
            Change::Ask(record) => self.ask(record)?,
            Change::Answer {
                request,
                report,
                reply,
            } => self.answer(request, report, *reply)?,
            Change::Recover {
                collection,
                expected,
                received,
            } => self.recover(collection, expected, received)?,
            Change::Claim(collection) => self.acquire(collection)?,
            Change::Relinquish(collection) => self.relinquish(collection)?,
            Change::Publish(items) => Effect::Publish(self.publish(items)?),
            Change::Put { record, via } => self.report(record, via.as_ref(), Condition::Report)?,
            Change::Edit {
                record,
                expected,
                via,
            } => self.report(
                record,
                via.as_ref(),
                expected
                    .as_ref()
                    .map_or(Condition::Vacant, Condition::Matches),
            )?,
            Change::Withdraw(v) => self.retire(v, false)?,
            Change::Remove(v) => self.retire(v, true)?,
            Change::Hold(v) => self.cleanup(v, false)?,
            Change::Finish(v) => self.cleanup(v, true)?,
            _ if !self.state.governs(self.origin) => return Err(Refusal::Denied),
            Change::Advance(to) if *to > self.state.now => Effect::Advance(*to),
            Change::Advance(_) => return Err(Refusal::InvalidTime),
            // A schema relies on meanings already in force. Even a steward needs
            // to be able to inspect the meanings it chooses to bind.
            Change::Define(schema) => {
                if !release
                    && (!schema.bindings().values().all(|k| self.understands(k))
                        || schema.result().is_some_and(|output| {
                            !self.reads(&Address::new(crate::standard::SCHEMA, output))
                        }))
                {
                    return Err(Refusal::InvalidDefinition);
                }
                Effect::Publish(
                    self.state
                        .language
                        .declare(schema)
                        .ok_or(Refusal::InvalidDefinition)?,
                )
            }
            // Only the first enrollment in an empty startup state creates the
            // steward. A name alone carries no administrative authority.
            Change::Enroll(name) => {
                if !identifier(name) || self.state.principals.contains_key(name) {
                    return Err(Refusal::InvalidPrincipal);
                }
                Effect::Enroll {
                    name: name.clone(),
                    steward: release && self.state.principals.is_empty(),
                }
            }
            Change::Grant(name, right) | Change::Revoke(name, right) => {
                if !self.state.principals.contains_key(name) || !self.valid_grant(right) {
                    return Err(Refusal::InvalidGrant);
                }
                if matches!(change, Change::Grant(..)) {
                    Effect::Grant(name.clone(), right.clone())
                } else {
                    Effect::Revoke(name.clone(), right.clone(), self.vacancy(name, right)?)
                }
            }
        };
        Ok(Admitted(effect))
    }
}
