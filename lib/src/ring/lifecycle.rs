// SPDX-License-Identifier: MPL-2.0

//! Decide one step of a record's life against the preceding state.
//!
//! A version answers “is this still the record I saw?” A grant answers
//! “may I do this now?” The Ring always checks the grant first.
use super::{Effect, Origin, Refusal, Right, Ring};
use crate::engine::records::{Expect, Mutation, Rejected, Removal};
use crate::{Address, Record, Status, Version};

// An author can require an editor to name its starting point. A meter
// reporting a whole new observation may have no reason to read the old one.
pub(super) enum Condition<'a> {
    Report,
    Request,
    Answer(u64),
    Recover,
    Vacant,
    Matches(&'a Version),
}

impl Ring<'_> {
    // Tracking discloses activity, including identical reports and pending
    // cleanup. Reading a field or discovering a name alone cannot reveal it.
    fn tracks(&self, key: &Address) -> bool {
        self.disclosure(key).tracks()
    }

    /// Read lifecycle information, including during cleanup. Returns None
    /// for hidden or absent records. Payloads still require ordinary grants.
    pub fn status(&self, key: &Address) -> Option<Status> {
        if !self.tracks(key) {
            return None;
        }
        self.state.status(key)
    }

    fn matches(&self, key: &Address, version: &Version) -> Result<(), Refusal> {
        if self
            .state
            .status(key)
            .is_some_and(|s| s.version == *version)
        {
            Ok(())
        } else {
            Err(Refusal::Conflict)
        }
    }

    pub(super) fn report(
        &self,
        record: &Record,
        via: Option<&Address>,
        condition: Condition<'_>,
    ) -> Result<Effect, Refusal> {
        // 1. The same gate checks ownership, route, contents and links for
        // every form of write. An edit gets no shortcut through a private room.
        self.check_write(record, via)?;
        let key = &record.address;
        let schema = self
            .state
            .language
            .schema(&key.type_name)
            .ok_or(Refusal::InvalidRecord)?;

        // The verb is part of admission. A normal write would bypass
        // the reservation and its deadline, even with a writer handle.
        if (schema.behavior() == Some(crate::Behavior::Request))
            != matches!(condition, Condition::Request)
            || schema.reserved() != matches!(condition, Condition::Answer(_))
        {
            return Err(Refusal::Denied);
        }

        // 2. Guard the difference between an empty address and an invisible
        // record. Even an expired report still occupies its address.
        match condition {
            Condition::Report if schema.requires_version() => return Err(Refusal::Denied),
            Condition::Report | Condition::Request | Condition::Answer(_) => {}
            Condition::Recover if !schema.requires_version() => {}
            Condition::Recover if self.tracks(key) => {}
            Condition::Recover => return Err(Refusal::Denied),
            _ if !self.tracks(key) => return Err(Refusal::Denied),
            Condition::Vacant if self.state.records.contains_key(key) => {
                return Err(Refusal::Conflict);
            }
            Condition::Vacant => {}
            Condition::Matches(v) => self.matches(key, v)?,
        }
        // 3. The same transition checks vacancy and revision for every
        // host. The Ring has already checked the issuing Engine above.
        let expected = match condition {
            Condition::Report | Condition::Answer(_) => Expect::Report,
            Condition::Request => Expect::Vacant,
            Condition::Recover => Expect::Unseen,
            Condition::Vacant => Expect::Vacant,
            Condition::Matches(v) => Expect::Version(v.number()),
        };
        let expires_at = if let Condition::Answer(until) = condition {
            Some(until)
        } else {
            schema
                .fresh_ticks()
                .map(|ticks| {
                    self.state
                        .now
                        .checked_add(ticks)
                        .ok_or(Refusal::InvalidTime)
                })
                .transpose()?
        };
        let admitted = self
            .state
            .records
            .admit(
                key,
                Mutation::Write {
                    value: record.clone(),
                    expected,
                    expires_at,
                },
            )
            .map_err(|error| match error {
                Rejected::Withdrawn => Refusal::Denied,
                _ => Refusal::Conflict,
            })?;
        Ok(Effect::Put {
            admitted,
            protected: matches!(self.origin, Origin::Release),
        })
    }

    pub(super) fn retire(&self, v: &Version, remove: bool) -> Result<Effect, Refusal> {
        let key = v.address();
        if self
            .state
            .language
            .schema(&key.type_name)
            .is_some_and(|s| s.reserved() || s.behavior() == Some(crate::Behavior::Request))
        {
            return Err(Refusal::Denied);
        }
        // The last writer may already have left. For an exclusive collection
        // the current writer must carry out the next step with its own grants.
        if !self.tracks(key)
            || !self.holds(&Right::Remove(key.clone()))
            || !self.may_operate(key, None)
            || !self.state.writable(key)
        {
            return Err(Refusal::Denied);
        }
        self.matches(key, v)?;
        let action = if remove {
            Mutation::Remove(v.number())
        } else {
            Mutation::Withdraw(v.number(), Removal::Explicit)
        };
        self.state
            .records
            .admit(key, action)
            .map(Effect::Lifecycle)
            .map_err(|error| match error {
                Rejected::Pending => Refusal::Pending,
                _ => Refusal::Conflict,
            })
    }

    pub(super) fn cleanup(&self, v: &Version, finish: bool) -> Result<Effect, Refusal> {
        // Register under the participant's own authenticated name. A chain
        // cannot make the last participant responsible for someone else's work.
        let Origin::Call([actor], None) = self.origin else {
            return Err(Refusal::Denied);
        };
        let key = v.address();
        if self
            .state
            .language
            .schema(&key.type_name)
            .is_some_and(|s| s.reserved() || s.behavior() == Some(crate::Behavior::Request))
        {
            return Err(Refusal::Denied);
        }
        if !self.tracks(key)
            || !self.holds(&Right::Finalize(key.clone()))
            || !self.state.writable(key)
        {
            return Err(Refusal::Denied);
        }
        self.matches(key, v)?;
        let name = actor.name().to_owned();
        let action = if finish {
            Mutation::Finish(v.number(), name.clone(), name)
        } else {
            if !self.state.current(key) {
                return Err(Refusal::Conflict);
            }
            Mutation::Hold(v.number(), name.clone(), name)
        };
        self.state
            .records
            .admit(key, action)
            .map(Effect::Lifecycle)
            .map_err(|error| match error {
                Rejected::Active | Rejected::WrongHolder | Rejected::Unheld => Refusal::Denied,
                _ => Refusal::Conflict,
            })
    }
}
