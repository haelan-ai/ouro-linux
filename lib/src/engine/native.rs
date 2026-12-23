// SPDX-License-Identifier: MPL-2.0

//! A system expressed as Foundation values. The caller presents Engine
//! credentials. The Ring checks the whole chain against the state it
//! borrows. The journal can record the proposal, including failures,
//! because only the steward can read that journal.
use super::{Cause, Claim, Event, Identity, Origin, Outcome, Principal, State, live, records};
use crate::ring::{Admitted, Effect};
use crate::{Address, Change, Record, Refusal, Ring};
use std::collections::BTreeSet;

// A native event keeps the proposal and the authenticated names. Credentials
// are borrowed for the judgment and cannot be recovered from the journal.
pub(super) struct Attempt {
    expired: Vec<Address>,
    cause: Cause,
    claim: Option<Claim>,
    change: Change,
}

impl live::Governed for State {
    type Origin<'a> = Origin<'a>;
    type Proposal = Change;
    type Trace = Attempt;
    type Plan = Admitted;
    type Output = Outcome;
    type Error = Refusal;

    fn exhausted() -> Refusal {
        Refusal::Conflict
    }

    fn judge(&self, origin: Origin<'_>, change: Change) -> (Attempt, Result<Admitted, Refusal>) {
        // Capture the request before judging it. Retain a description of the
        // presented handle, never the live capability. An unrecognized identity
        // still occupies its place in the chain.
        let claim = match origin {
            Origin::Call(_, Some(handle)) | Origin::Recovery(_, handle, _) => {
                Some(handle.claim().clone())
            }
            _ => None,
        };
        let cause = match origin {
            Origin::Release => Cause::Release,
            Origin::Recovery(ids, _, _) => Cause::Call(
                ids.iter()
                    .map(|id| self.principal(id).map(|_| id.name().to_owned()))
                    .collect(),
            ),
            Origin::Call(ids, _) => Cause::Call(
                ids.iter()
                    .map(|id| self.principal(id).map(|_| id.name().to_owned()))
                    .collect(),
            ),
        };

        let result = Ring::new(self, origin).admit(&change);
        let expired = match (&change, &result) {
            (Change::Advance(to), Ok(_)) => self.expiring(*to),
            _ => Vec::new(),
        };
        (
            Attempt {
                cause,
                claim,
                change,
                expired,
            },
            result,
        )
    }

    fn install_plan(&mut self, trace: &Attempt, admitted: Admitted) -> Outcome {
        self.install(
            admitted,
            &trace.cause,
            trace.claim.as_ref().map(|c| c.generation),
        )
    }

    fn record(&mut self, first: u64, trace: Attempt, result: &Result<Outcome, Refusal>) {
        debug_assert_eq!(self.history.len() as u64 + 1, first);
        self.history.push(Event {
            tick: self.now,
            expired: trace.expired,
            cause: trace.cause,
            claim: trace.claim,
            change: trace.change,
            decision: result.as_ref().map(|_| ()).map_err(|e| *e),
        });
    }
}

impl State {
    // The Ring already admitted the enclosing definition or ownership
    // decision. These records have no separate user cleanup or expiry.
    pub(super) fn publish_managed(&mut self, record: Record) {
        let key = record.address.clone();
        self.index_change(&key);
        self.records
            .apply(
                &key,
                records::Mutation::Write {
                    value: record,
                    expected: records::Expect::Report,
                    expires_at: None,
                },
            )
            .expect("admitted system record");
    }

    fn install(&mut self, admitted: Admitted, cause: &Cause, generation: Option<u64>) -> Outcome {
        match admitted.consume() {
            // The Ring has checked the entire candidate language and every record
            // that describes it. Readers cannot observe this loop halfway through.
            Effect::Publish(publication) => {
                for record in publication.records {
                    self.publish_managed(record);
                }
                self.language = publication.language;
            }
            Effect::Enroll { name, steward } => {
                let credential = self
                    .principals
                    .enroll(
                        name.clone(),
                        Principal {
                            steward,
                            grants: BTreeSet::new(),
                        },
                    )
                    .expect("the Ring admitted a vacant name");
                return Outcome::Enrolled(Identity { name, credential });
            }
            Effect::Grant(name, right) => {
                self.principals
                    .get_mut(&name)
                    .expect("admitted principal")
                    .grants
                    .insert(right);
            }
            Effect::Ownership(claim, record) => return self.install_claim(claim, record),
            // A withdrawn claim grant can leave a collection vacant. Install that
            // record in the same transition as the withdrawal.
            Effect::Revoke(name, right, vacancy) => {
                if let Some(record) = vacancy {
                    self.publish_managed(record);
                }
                self.principals
                    .get_mut(&name)
                    .expect("admitted principal")
                    .grants
                    .remove(&right);
            }
            Effect::Put {
                admitted,
                protected,
            } => {
                if protected {
                    self.protected.insert(admitted.key().clone());
                }
                self.install_report(admitted, cause, generation);
            }
            Effect::Request {
                key,
                reservation,
                row,
            } => {
                self.requests.insert(key, reservation);
                self.install_report(row, cause, generation);
            }
            Effect::Configuration(rows) | Effect::Recovery(rows) => {
                // One journal decision covers the entire checked collection.
                // No observer can see a prefix of a failed batch.
                for row in rows {
                    self.install_report(row, cause, generation);
                }
            }
            Effect::Advance(to) => self.now = to,
            Effect::Lifecycle(step) => {
                self.index_change(step.key());
                // Cleanup advances a version without producing another sample.
                if let records::Transition::Deleted(record) = self.records.install(step) {
                    self.revisions.remove(&record.address);
                }
            }
        }
        Outcome::Applied
    }
}
