// SPDX-License-Identifier: MPL-2.0

//! A writer number is the address of a session. Only this store can issue
//! the credential that goes with it. A socket must also present the peer
//! that opened the session on this service.
//!
//! Session lookup, claim admission and disconnect all use the store lock.
//! A call may have left the transport before the stream closed. The claim
//! path therefore checks the credential again under that same lock.
#[cfg(test)]
mod tests;

use super::{Collection, Error, Result, State, Store, refuse_schema};
use protocol::authority::{Credential, Directory};
use std::sync::Arc;

/// A writer's public number and its private enrollment. The store itself
/// can attribute a condition without issuing any program a credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Writer(pub(crate) u64, Option<Credential>);

impl Writer {
    pub(super) const STORE: Self = Self(0, None);
}

/// Distinct listeners on one store have separate sessions. The in-memory
/// transport exercise has no Unix peer and never acquires a root identity.
#[derive(Default)]
pub(super) enum Endpoint {
    #[default]
    Unix,
    // Only the server prepared from the release can admit other users.
    Production(crate::server::Peers),
    #[cfg(test)]
    Test,
}

enum Participant {
    Local,
    Connection(Arc<Endpoint>, Option<u32>),
}

#[derive(Default)]
pub(super) struct Writers {
    last: u64,
    enrolled: Directory<u64, Participant>,
}

impl Writers {
    fn enroll(&mut self, participant: Participant) -> Writer {
        self.last = self.last.checked_add(1).expect("writer numbers exhausted");
        let credential = self
            .enrolled
            .enroll(self.last, participant)
            .expect("fresh writer number");
        Writer(self.last, Some(credential))
    }

    pub(super) fn active(&self, writer: Writer) -> bool {
        self.participant(writer).is_some()
    }

    fn participant(&self, writer: Writer) -> Option<&Participant> {
        self.enrolled.authenticate(&writer.0, writer.1?)
    }

    // Local callers can yield a claim and acquire a new one. A dropped
    // connection also gives up its enrollment and must open a new session.
    pub(super) fn depart(&mut self, writer: Writer) -> bool {
        match self.participant(writer) {
            Some(Participant::Local) => true,
            Some(Participant::Connection(..)) => {
                self.enrolled.withdraw(&writer.0, writer.1.unwrap())
            }
            None => false,
        }
    }
}

impl Store {
    /// Enroll an in-process participant with no claims.
    pub fn writer(&self) -> Writer {
        self.state().writers.enroll(Participant::Local)
    }

    pub(super) fn connect(&self, endpoint: &Arc<Endpoint>, user: Option<u32>) -> Result<Writer> {
        if !match &**endpoint {
            Endpoint::Unix => user.is_some(),
            Endpoint::Production(peers) => user.is_some_and(|uid| peers.admits(uid)),
            #[cfg(test)]
            Endpoint::Test => user.is_none(),
        } {
            return Err(Error::Denied("missing or unexpected peer identity".into()));
        }
        Ok(self
            .state()
            .writers
            .enroll(Participant::Connection(endpoint.clone(), user)))
    }

    pub(super) fn resume(
        &self,
        endpoint: &Arc<Endpoint>,
        user: Option<u32>,
        number: u64,
    ) -> Option<Writer> {
        let state = self.state();
        let credential = state.writers.enrolled.resume(&number, |entry| {
            matches!(entry, Participant::Connection(opened, who)
                if Arc::ptr_eq(opened, endpoint) && *who == user)
        })?;
        Some(Writer(number, Some(credential)))
    }

    #[cfg(test)]
    pub(super) fn claimed_by(
        &self,
        endpoint: &Arc<Endpoint>,
        user: u32,
        collection: &Collection,
    ) -> bool {
        self.state().claimed_by(endpoint, user, collection)
    }
}

impl State {
    pub(super) fn claimed_by(
        &self,
        endpoint: &Arc<Endpoint>,
        user: u32,
        collection: &Collection,
    ) -> bool {
        self.claims.get(collection).is_some_and(|writer| {
            matches!(self.writers.participant(*writer),
                Some(Participant::Connection(opened, Some(who)))
                if Arc::ptr_eq(opened, endpoint) && *who == user)
        })
    }
}

impl State {
    fn check_writer(&self, writer: Writer, collections: &[Collection]) -> Result<()> {
        if self.writers.participant(writer).is_none() {
            return Err(Error::Denied("writer is not enrolled here".into()));
        }
        refuse_schema(collections)?;
        for wanted in collections {
            // A late completion still refers to the departing writer's
            // schema. No replacement can reclassify that value mid-cleanup.
            if !self.claims.contains_key(wanted)
                && !self.persisted.contains(wanted)
                && self
                    .records
                    .values()
                    .any(|r| r.phase == super::Phase::Deleting && r.key.is_in(wanted))
            {
                return Err(Error::Denied(format!(
                    "{} still has outstanding cleanup",
                    wanted.r#type
                )));
            }
            if !wanted.r#type.is_empty() && !crate::names::is_type(&wanted.r#type) {
                return Err(Error::Denied(format!(
                    "{} is not a versioned record type",
                    wanted.r#type
                )));
            }
            if !wanted.matches_namespace() {
                return Err(Error::Denied(format!(
                    "{}/{}: a namespace holds only its own types, {}.<kind>",
                    wanted.namespace(),
                    wanted.r#type,
                    wanted.namespace()
                )));
            }
        }
        Ok(())
    }

    pub(super) fn can_take(&self, writer: Writer, collections: &[Collection]) -> Result<()> {
        self.check_writer(writer, collections)?;
        self.claims
            .check(&writer, collections)
            .map_err(|key| Error::Claimed(key.clone()))
    }

    pub(super) fn take(&mut self, writer: Writer, collections: &[Collection]) -> Result<()> {
        self.check_writer(writer, collections)?;
        self.claims
            .acquire(&writer, collections)
            .map_err(|key| Error::Claimed(key.clone()))
    }
}
