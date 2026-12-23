// SPDX-License-Identifier: MPL-2.0

//! Linux authenticates the program and decodes the bytes. The Ring checks
//! its authority. The Engine owns the writable tables. This adapter
//! translates committed transitions into the events the socket delivers.
//!
//! A label such as "mirror" says which work remains. Only the original
//! participant can say that work is complete. Waiting for it is distinct
//! from granting it permission to change the underlying report.
use super::{
    Collection, Condition, Error, Event, Key, Phase, Record, Result, State, Store, Writer,
};
use protocol::record::Stored;
use protocol::records::{Expect, Mutation, Records, Rejected, Removal, Stage, Transition};
use protocol::{
    Engine,
    enforcement::{self, Checked, Service},
    hosted::{self, Edit, Failure},
};
use std::num::NonZeroUsize;
use std::ops::Deref;

// The local investigation window is independent of socket backpressure.
const DECISION_WINDOW: usize = 1024;

mod conditions;
#[cfg(test)]
mod tests;

impl Stage for Phase {
    fn from_withdrawal(withdrawn: bool) -> Self {
        if withdrawn {
            Self::Deleting
        } else {
            Self::Active
        }
    }
}

/// The authenticated program survives a reconnect. A host with no signed
/// assignment can bind a test participant only to its original session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Holder {
    Host,
    Program(u32),
    Session(Writer),
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Cause {
    Writer(Writer),
    Cleanup(Holder),
    Configuration,
    Request,
    Expiry,
    Fetch,
    Release(Writer),
    Publication,
    Recovery,
}

/// Body-free receipts of the live Engine. Local inspection requires
/// access to the trusted host, independently of any socket capability.
pub type Decision = hosted::Decision<Key>;

impl Cause {
    fn describe(self) -> String {
        match self {
            Self::Writer(writer) => format!("writer {}", writer.0),
            Self::Release(writer) => format!("release {}", writer.0),
            Self::Cleanup(Holder::Program(uid)) => format!("program {uid}"),
            Self::Cleanup(Holder::Session(writer)) => format!("session {}", writer.0),
            Self::Cleanup(Holder::Host) => "host".into(),
            Self::Configuration => "configuration".into(),
            Self::Request => "request".into(),
            Self::Expiry => "expiry".into(),
            Self::Fetch => "fetch".into(),
            Self::Publication => "publication".into(),
            Self::Recovery => "recovery".into(),
        }
    }
}

type Proposal = Mutation<Record, Holder>;

type Report = (
    Checked<Key, Record>,
    Option<protocol::foundation::Vocabulary>,
);

type Judgment = Stored<(Condition, Writer), Phase>;

/// One Engine owns both representations. Keeping the fields private
/// prevents a service from installing records through a mutable map.
pub(super) struct Inventory {
    engine: Engine<hosted::Hosted<Record, Judgment, Holder>>,
}

impl Default for Inventory {
    fn default() -> Self {
        Self {
            engine: Engine::hosted(NonZeroUsize::new(DECISION_WINDOW).unwrap()),
        }
    }
}

// Readers borrow a snapshot under the store lock. No mutable dereference
// exists, including for bootstrap, restore and schema publication.
impl Deref for Inventory {
    type Target = Records<Record, Holder>;
    fn deref(&self) -> &Self::Target {
        self.engine.records()
    }
}

pub(super) fn body(key: &Key, spec: Vec<u8>) -> Record {
    // The Engine stamps the accepted revision, phase and cleanup labels.
    Record {
        key: key.clone(),
        spec,
        version: 0,
        phase: Phase::Active,
        finalizers: Vec::new(),
    }
}

fn write(key: &Key, spec: Vec<u8>, expected: Expect) -> Proposal {
    Mutation::Write {
        value: body(key, spec),
        expected,
        expires_at: None,
    }
}

fn failure(reason: Failure<Key>) -> Error {
    match reason {
        Failure::Refused(key, reason) => refused(&key, reason),
        Failure::Duplicate(key) => Error::Denied(format!("{key} appears twice")),
        Failure::Occupied(key) => Error::Exists(key),
        Failure::Stale(key) => Error::Denied(format!("{key} changed during review")),
        Failure::Exhausted => Error::Denied("mutation sequence exhausted".into()),
        Failure::Denied | Failure::Empty => Error::Denied("no admitted change".into()),
    }
}

fn event(step: Transition<Record>) -> Event {
    match step {
        Transition::Created(r) => Event::Created(r),
        Transition::Updated(r) => Event::Updated(r),
        Transition::Deleted(r) => Event::Deleted(r),
    }
}

impl Inventory {
    fn submit(
        &mut self,
        key: &Key,
        cause: Cause,
        action: &'static str,
        proposal: Result<Edit<Record, Holder>>,
    ) -> Result<Option<Event>> {
        let edit = proposal.inspect_err(|error| {
            self.engine.refuse(
                cause.describe(),
                vec![key.clone()],
                action,
                matches!(error, Error::Conflict { .. }),
            );
        })?;
        Ok(self
            .engine
            .transact(cause.describe(), vec![edit])
            .map_err(failure)?
            .pop()
            .map(event))
    }

    // One call admits all edits before the first installation. Event
    // delivery starts after the last installation and its receipt.
    fn batch(
        &mut self,
        cause: Cause,
        edits: Vec<Edit<Record, Holder>>,
        basis: Vec<(Key, u64)>,
    ) -> Result<Vec<Event>> {
        if edits.is_empty() && basis.is_empty() {
            return Ok(Vec::new());
        }
        Ok(self
            .engine
            .based_on(cause.describe(), edits, basis)
            .map_err(failure)?
            .into_iter()
            .map(event)
            .collect())
    }

    pub(super) fn refuse_review(&mut self, proposals: Vec<Key>) {
        self.engine
            .refuse(Cause::Configuration.describe(), proposals, "review", false);
    }

    pub(super) fn configure(
        &mut self,
        stale: Vec<Key>,
        basis: Vec<(Key, u64)>,
        documents: &[(Key, Vec<u8>)],
    ) -> Result<Vec<Event>> {
        let mut edits = Vec::with_capacity(stale.len() + documents.len());
        for key in stale {
            let version = self[&key].version;
            edits.push(Edit::service(
                key,
                "withdraw",
                Mutation::Withdraw(version, Removal::WhenClear),
                Service::Configuration,
            ));
        }
        for (key, spec) in documents {
            // Reapplying the same value should leave its revision alone.
            // A frozen value still requires the Engine's withdrawal check.
            if !self.recovered(key)
                && self
                    .get(key)
                    .is_some_and(|r| r.phase == Phase::Active && r.spec == *spec)
            {
                continue;
            }
            edits.push(Edit::service(
                key.clone(),
                "report",
                write(key, spec.clone(), Expect::Report),
                Service::Configuration,
            ));
        }
        self.batch(Cause::Configuration, edits, basis)
    }

    pub(super) fn restore(&mut self, changes: Vec<(Key, Vec<u8>)>) -> Result<Vec<Event>> {
        let edits = changes
            .into_iter()
            .map(|(key, spec)| {
                let value = write(&key, spec, Expect::Unseen);
                Edit::service(key, "restore", value, Service::Recovery)
            })
            .collect();
        self.batch(Cause::Recovery, edits, Vec::new())
    }

    pub(super) fn put(&mut self, key: &Key, spec: Vec<u8>, cause: Cause) -> Result<Option<Event>> {
        if !self.recovered(key) && self.get(key).is_some_and(|old| old.spec == spec) {
            return Ok(None);
        }
        self.submit(
            key,
            cause,
            "report",
            Ok(Edit::service(
                key.clone(),
                "report",
                write(key, spec, Expect::Report),
                Service::Publication,
            )),
        )
    }

    // End a report on disconnect, expiration or consumption. A cleanup
    // obligation keeps its last value frozen until its holder finishes.
    pub(super) fn retire(&mut self, key: &Key, cause: Cause) -> Result<Option<Event>> {
        let Some(r) = self.get(key) else {
            return Ok(None);
        };
        let purpose = match cause {
            Cause::Publication => Service::Publication,
            Cause::Release(_) => Service::Release,
            Cause::Fetch => Service::Fetch,
            _ => return Err(Error::Denied(format!("{key}: unknown withdrawal purpose"))),
        };
        self.submit(
            key,
            cause,
            "withdraw",
            Ok(Edit::service(
                key.clone(),
                "withdraw",
                Mutation::Withdraw(r.version, Removal::WhenClear),
                purpose,
            )),
        )
    }

    // Reserve room in the decision sequence before installing any row.
    // The caller retains the store lock through the whole installation.
    pub(super) fn fits(&self, count: usize) -> bool {
        self.engine.fits(count)
    }

    // Release the request and the reply it still owns in one decision.
    pub(super) fn expire(&mut self, keys: impl Iterator<Item = Key>) -> Result<Vec<Event>> {
        let edits = keys
            .filter_map(|key| {
                let version = self.get(&key)?.version;
                Some(Edit::service(
                    key,
                    "withdraw",
                    Mutation::Withdraw(version, Removal::WhenClear),
                    Service::Expiry,
                ))
            })
            .collect();
        self.batch(Cause::Expiry, edits, Vec::new())
    }

    pub(super) fn ask(&mut self, key: &Key, spec: Vec<u8>) -> Result<Event> {
        self.submit(
            key,
            Cause::Request,
            "report",
            Ok(Edit::service(
                key.clone(),
                "report",
                write(key, spec, Expect::Vacant),
                Service::Request,
            )),
        )?
        .ok_or_else(|| Error::Exists(key.clone()))
    }
}

fn refused(key: &Key, reason: Rejected) -> Error {
    match reason {
        Rejected::Occupied => Error::Exists(key.clone()),
        Rejected::Absent => Error::NotFound(key.clone()),
        Rejected::Conflict(current) => Error::Conflict {
            key: key.clone(),
            current,
        },
        Rejected::Withdrawn => Error::Deleting(key.clone()),
        Rejected::WrongHolder => {
            Error::Denied(format!("{key}: the cleanup belongs to another participant"))
        }
        Rejected::Active => Error::Denied(format!("{key}: cleanup requires withdrawal")),
        _ => Error::Denied(format!("{key}: lifecycle refused {reason:?}")),
    }
}

impl State {
    // A document can outlive its writer. Its admitted behavior continues
    // to govern reads until its schema is retired or replaced.
    pub(super) fn read_class(&self, c: &Collection) -> pki::Class {
        use crate::described::Kind;
        if self.secrets.contains(c) {
            return pki::Class::Secret;
        }
        match self.intents.get(c) {
            Some(Some(_)) => pki::Class::Intent,
            Some(None) => pki::Class::Config,
            None => match self.published.schema(c).map(|schema| schema.kind()) {
                Some(Kind::Config) => pki::Class::Config,
                Some(Kind::Ask) => pki::Class::Intent,
                Some(Kind::Secret) => pki::Class::Secret,
                Some(Kind::State) | None => pki::Class::State,
            },
        }
    }
}

impl State {
    // A disconnected writer may have left a frozen record. Its schema
    // still explains which fields are sensitive until the very last
    // holder finishes. A persistent record keeps its schema between owners.
    pub(super) fn release_schema_if_empty(&mut self, collection: &Collection) {
        if !self.claims.contains_key(collection)
            && !self.persisted.contains(collection)
            && !self.records.keys().any(|key| key.is_in(collection))
            && let Some(event) = self.published.release(&mut self.records, collection)
        {
            self.notify(event);
        }
    }

    // Notify only after installation. Watchers cannot observe a candidate,
    // an intermediate deletion or a second event for a repeated operation.
    pub(super) fn deliver(&mut self, event: Option<Event>) {
        if let Some(event) = event {
            self.notify(event);
        }
    }

    pub(super) fn retire(&mut self, key: &Key, cause: Cause) -> Result<()> {
        let event = self.records.retire(key, cause)?;
        self.deliver(event);
        Ok(())
    }

    pub(super) fn write_report(
        &mut self,
        writer: Writer,
        key: &Key,
        action: &'static str,
        proposal: Result<Report>,
        expected: Expect,
    ) -> Result<Record> {
        let mut definition = None;
        let event = self.records.submit(
            key,
            Cause::Writer(writer),
            action,
            proposal.map(|(checked, addition)| {
                definition = addition;
                Edit::report(checked, action, expected)
            }),
        )?;
        let Some(Event::Created(r) | Event::Updated(r)) = &event else {
            unreachable!("a write installs one value")
        };
        let record = r.clone();
        if let Some(vocabulary) = definition {
            self.install_definition(vocabulary);
        }
        self.deliver(event);
        Ok(record)
    }
}

impl Store {
    /// Inspect the ordered window of record decisions from the trusted
    /// host. This local interface is never served to socket readers.
    pub fn decisions(&self) -> Vec<Decision> {
        self.state().records.engine.decisions().cloned().collect()
    }

    /// Withdraw exactly the revision the writer observed. Its request to
    /// remove remains in force until the last obligation is complete.
    pub fn delete(&self, writer: Writer, key: &Key, version: u64) -> Result<()> {
        let mut state = self.state();
        let proposal = state
            .authorize(writer, key)
            .map(|authorized| Edit::withdraw(authorized, version));
        let event = state
            .records
            .submit(key, Cause::Writer(writer), "withdraw", proposal)?;
        state.deliver(event);
        Ok(())
    }

    /// The trusted in-process host reserves one of its own obligations.
    /// Socket programs must instead supply a revision and their own identity.
    pub fn add_finalizer(&self, key: &Key, name: &str) -> Result<()> {
        self.cleanup(key, name, Holder::Host, None, false)
    }

    /// Complete a host obligation. This cannot finish a program's work.
    pub fn remove_finalizer(&self, key: &Key, name: &str) -> Result<()> {
        self.cleanup(key, name, Holder::Host, None, true)
    }

    pub(super) fn cleanup(
        &self,
        key: &Key,
        label: &str,
        holder: Holder,
        expected: Option<(Writer, u64)>,
        finish: bool,
    ) -> Result<()> {
        let mut state = self.state();
        let action = if finish { "finish" } else { "hold" };
        let proposal = (|| {
            let current = expected.is_none_or(|(writer, _)| state.writers.active(writer));
            let record = state
                .records
                .get(key)
                .ok_or_else(|| Error::NotFound(key.clone()))?;
            // A setting can outlive its writer. Its admitted class still
            // excludes it from cleanup even after the session has closed.
            let eligible = !state.published.owns(key)
                && matches!(state.read_class(&key.collection()), pki::Class::State);
            let version = expected.map_or(record.version, |(_, version)| version);
            enforcement::cleanup(key.clone(), holder, version, label, current, eligible)
                .map(|obligation| Edit::cleanup(obligation, finish))
                .ok_or_else(|| Error::Denied(format!("{key}: invalid cleanup obligation")))
        })();
        let event = state
            .records
            .submit(key, Cause::Cleanup(holder), action, proposal)?;
        let removed = matches!(event, Some(Event::Deleted(_)));
        state.deliver(event);
        if removed {
            state.release_schema_if_empty(&key.collection());
        }
        Ok(())
    }
}
