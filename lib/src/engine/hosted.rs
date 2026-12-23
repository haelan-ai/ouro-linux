// SPDX-License-Identifier: MPL-2.0

//! A host can retain encoded values and separately typed judgments while
//! the Engine owns their revisions, installation and joint decision history.
//!
//! This interface is for the service that authenticates participants and
//! supplies evidence to the Ring. A participant receives a filtered view from
//! that service. Giving it this Engine would hand it the host's authority.
//! The descriptive cause never authenticates a participant.

use super::Engine;
use super::live::Governed;
use super::records::{Admitted, Entry, Mutation, Records, Rejected, Transition};
use crate::ring::enforcement::{Authorized, Checked, Cleanup, Service};
use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

#[cfg(test)]
mod tests;

/// The host's private state. The two representations share one address
/// space and one sequence. A judgment cannot be read as an ordinary body.
pub struct Hosted<R: Entry, J: Entry<Key = R::Key>, H> {
    records: Records<R, H>,
    judgments: Records<J, H>,
    limit: usize,
    decisions: VecDeque<Decision<R::Key>>,
}

/// One receipt. No body, secret or usable credential is retained here.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Decision<K> {
    /// Position of this receipt, starting at one.
    pub sequence: u64,
    /// Position of the first receipt for this submission.
    pub transaction: u64,
    /// Exact prior revisions relied on by the entire transaction. The
    /// addresses remain private even when the new value is public.
    pub basis: Arc<[(K, u64)]>,
    /// Address under consideration.
    pub key: K,
    /// Description of the host operation or authenticated participant.
    pub cause: String,
    /// Operation as named by the host.
    pub action: &'static str,
    /// Revision before the attempt, if present.
    pub before: Option<u64>,
    /// Revision after the attempt. Removal leaves this empty.
    pub after: Option<u64>,
    /// Body-free result suitable for local diagnostics.
    pub outcome: &'static str,
}

/// One candidate. Checks on a batch all read the same preceding state.
/// A caller cannot replace the value after validation.
///
/// ```compile_fail
/// use ouro::{Record, engine::{hosted::Edit, records::Mutation}};
/// fn swap(edit: &mut Edit<Record, u32>, unchecked: Mutation<Record, u32>) {
///     edit.mutation = unchecked;
/// }
/// ```
pub struct Edit<R: Entry, H> {
    key: R::Key,
    action: &'static str,
    mutation: Mutation<R, H>,
    origin: Source,
}

enum Source {
    Writer,
    Cleanup,
    System(Service),
}

impl<R: Entry, H> Edit<R, H> {
    /// The Ring checked the exact value and its destination together.
    /// Neither field can be replaced after the host hands them over.
    pub fn report(
        checked: Checked<R::Key, R>,
        action: &'static str,
        expected: super::records::Expect,
    ) -> Self {
        Self {
            key: checked.key,
            action,
            mutation: Mutation::Write {
                value: checked.value,
                expected,
                expires_at: None,
            },
            origin: Source::Writer,
        }
    }

    /// Withdrawal needs the writer's authority but has no proposed body.
    pub fn withdraw(authorized: Authorized<R::Key>, version: u64) -> Self {
        Self {
            key: authorized.key,
            action: "withdraw",
            mutation: Mutation::Withdraw(version, super::records::Removal::WhenClear),
            origin: Source::Writer,
        }
    }

    /// A host supplies the identity bound to the cleanup grant. The Ring
    /// checks the target and the holder again before any revision advances.
    pub fn cleanup(obligation: Cleanup<R::Key, H>, finish: bool) -> Self {
        let Cleanup {
            key,
            version,
            label,
            holder,
        } = obligation;
        let (action, mutation) = if finish {
            ("finish", Mutation::Finish(version, label, holder))
        } else {
            ("hold", Mutation::Hold(version, label, holder))
        };
        Self {
            key,
            action,
            mutation,
            origin: Source::Cleanup,
        }
    }

    /// System operations come from the trusted service. The operation has
    /// to match the declared purpose even if its label says otherwise.
    pub fn service(
        key: R::Key,
        action: &'static str,
        mutation: Mutation<R, H>,
        service: Service,
    ) -> Self {
        Self {
            key,
            action,
            mutation,
            origin: Source::System(service),
        }
    }

    fn permits(&self, judgment: bool) -> bool {
        match self.origin {
            Source::System(task) => task.permits(&self.mutation, judgment),
            Source::Writer => {
                !judgment
                    && !matches!(
                        self.mutation,
                        Mutation::Write {
                            expected: super::records::Expect::Unseen,
                            ..
                        }
                    )
            }
            Source::Cleanup => {
                !judgment && matches!(self.mutation, Mutation::Hold(..) | Mutation::Finish(..))
            }
        }
    }
}

/// What stopped the complete submission.
#[derive(Debug, Eq, PartialEq)]
pub enum Failure<K> {
    /// A host check failed before the body could enter the Engine.
    Denied,
    /// No change was supplied.
    Empty,
    /// A repeated destination cannot be judged twice against one revision.
    Duplicate(K),
    /// An address can have only one representation.
    Occupied(K),
    /// The Ring refused a transition at this address.
    Refused(K, Rejected),
    /// A report behind this decision changed or was withdrawn.
    Stale(K),
    /// The complete decision would overflow the sequence.
    Exhausted,
}

pub(super) enum Proposal<R: Entry, J: Entry<Key = R::Key>, H> {
    Records(Vec<Edit<R, H>>, Vec<(R::Key, u64)>),
    Judgment(Edit<J, H>),
    Denied(Vec<R::Key>, &'static str, bool),
}

pub(super) enum Plan<R: Entry, J: Entry<Key = R::Key>, H> {
    Records(Vec<Admitted<R, H>>),
    Judgment(Option<Admitted<J, H>>),
}

pub(super) enum Installed<R, J> {
    Records(Vec<Transition<R>>),
    Judgment(Option<Transition<J>>),
}

pub(super) struct Trace<K> {
    cause: String,
    rows: Vec<Row<K>>,
    basis: Arc<[(K, u64)]>,
    conflict: bool,
}

struct Row<K> {
    key: K,
    action: &'static str,
    before: Option<u64>,
    judgment: bool,
}

impl<R: Entry, J: Entry<Key = R::Key>, H: Clone + Eq> Engine<Hosted<R, J, H>> {
    /// Start an empty host inventory. The window bounds local diagnostics.
    /// A durable history is a separate responsibility of the host.
    pub fn hosted(limit: std::num::NonZeroUsize) -> Self {
        Self {
            state: Hosted {
                records: Records::default(),
                judgments: Records::default(),
                limit: limit.get(),
                decisions: VecDeque::new(),
            },
            sequence: 0,
        }
    }

    /// Borrow the current records. There is no mutable table accessor.
    ///
    /// ```compile_fail
    /// use ouro::{Engine, Record, engine::hosted::Hosted};
    /// fn bypass(service: &mut Engine<Hosted<Record, Record, String>>) {
    ///     *service.records() = Default::default();
    /// }
    /// ```
    pub fn records(&self) -> &Records<R, H> {
        &self.state.records
    }

    /// Borrow only the judgments.
    pub fn judgments(&self) -> &Records<J, H> {
        &self.state.judgments
    }

    /// Receipts in order. The first position reveals any evicted prefix.
    pub fn decisions(&self) -> impl Iterator<Item = &Decision<R::Key>> {
        self.state.decisions.iter()
    }

    /// Check capacity before a host operation reserves related resources.
    /// The final decision always checks this again.
    pub fn fits(&self, count: usize) -> bool {
        self.sequence.checked_add(count as u64).is_some()
    }

    /// Submit a set of independent destinations together. No observer gets
    /// a change until every destination has been installed and recorded.
    pub fn transact(
        &mut self,
        cause: String,
        edits: Vec<Edit<R, H>>,
    ) -> Result<Vec<Transition<R>>, Failure<R::Key>> {
        self.based_on(cause, edits, Vec::new())
    }

    /// Apply changes only while all the supporting records are still
    /// active at the exact revisions supplied by this host. Revisions
    /// are meaningful within this run and do not grant access. A review
    /// can confirm the existing settings. With evidence and no edits,
    /// the decision names the evidence and emits no change.
    pub fn based_on(
        &mut self,
        cause: String,
        edits: Vec<Edit<R, H>>,
        basis: Vec<(R::Key, u64)>,
    ) -> Result<Vec<Transition<R>>, Failure<R::Key>> {
        if edits.is_empty() && basis.is_empty() {
            return Err(Failure::Empty);
        }
        let Installed::Records(changes) = self.submit(cause, Proposal::Records(edits, basis))?
        else {
            unreachable!("record submission")
        };
        Ok(changes)
    }

    /// Publish or withdraw one judgment in the same history as the records.
    pub fn judge(
        &mut self,
        cause: String,
        edit: Edit<J, H>,
    ) -> Result<Option<Transition<J>>, Failure<R::Key>> {
        let Installed::Judgment(change) = self.submit(cause, Proposal::Judgment(edit))? else {
            unreachable!("judgment submission")
        };
        Ok(change)
    }

    /// Account for a refused host check without retaining the body or error.
    pub fn refuse(
        &mut self,
        cause: String,
        keys: Vec<R::Key>,
        action: &'static str,
        conflict: bool,
    ) {
        if !keys.is_empty() {
            let _ = self.submit(cause, Proposal::Denied(keys, action, conflict));
        }
    }
}

// A repeated cleanup from the same holder and a repeated withdrawal
// acknowledge an existing decision. Neither publishes a second event.
fn check<R: Entry, H: Clone + Eq>(
    table: &Records<R, H>,
    edit: Edit<R, H>,
) -> Result<Option<Admitted<R, H>>, Failure<R::Key>> {
    let withdrawing = matches!(edit.mutation, Mutation::Withdraw(..));
    match table.admit(&edit.key, edit.mutation) {
        Ok(plan) => Ok(Some(plan)),
        Err(Rejected::Held) => Ok(None),
        Err(Rejected::Unheld) if table.life(&edit.key).is_some_and(|life| life.withdrawn()) => {
            Ok(None)
        }
        Err(Rejected::Withdrawn) if withdrawing => Ok(None),
        Err(reason) => Err(Failure::Refused(edit.key, reason)),
    }
}

impl<R: Entry, J: Entry<Key = R::Key>, H: Clone + Eq> Governed for Hosted<R, J, H> {
    type Origin<'a> = String;
    type Proposal = Proposal<R, J, H>;
    type Trace = Trace<R::Key>;
    type Plan = Plan<R, J, H>;
    type Output = Installed<R, J>;
    type Error = Failure<R::Key>;

    fn exhausted() -> Self::Error {
        Failure::Exhausted
    }

    fn width(trace: &Self::Trace) -> usize {
        trace.rows.len()
    }

    fn judge(
        &self,
        cause: String,
        proposal: Self::Proposal,
    ) -> (Self::Trace, Result<Self::Plan, Self::Error>) {
        let mut trace = Trace {
            cause,
            rows: Vec::new(),
            basis: Arc::default(),
            conflict: false,
        };
        let plan = match proposal {
            Proposal::Denied(keys, action, conflict) => {
                trace.conflict = conflict;
                trace.rows = keys
                    .into_iter()
                    .map(|key| Row {
                        before: self.records.life(&key).map(|r| r.number),
                        key,
                        action,
                        judgment: false,
                    })
                    .collect();
                Err(Failure::Denied)
            }
            Proposal::Judgment(edit) => {
                trace.rows.push(Row {
                    key: edit.key.clone(),
                    before: self.judgments.life(&edit.key).map(|r| r.number),
                    action: edit.action,
                    judgment: true,
                });
                if !edit.permits(true) {
                    Err(Failure::Denied)
                } else if self.records.witnessed(&edit.key) {
                    Err(Failure::Occupied(edit.key))
                } else {
                    check(&self.judgments, edit).map(Plan::Judgment)
                }
            }
            Proposal::Records(edits, basis) => {
                // Gather the subjects first. A late refusal must explain why
                // the other rows of this submission did not change either.
                trace.rows = edits
                    .iter()
                    .map(|edit| Row {
                        key: edit.key.clone(),
                        action: edit.action,
                        before: self.records.life(&edit.key).map(|r| r.number),
                        judgment: false,
                    })
                    .collect();
                // A review that confirms the current settings still has a
                // cause. Give each supporting record a receipt without
                // inventing an edit or increasing a setting's revision.
                if trace.rows.is_empty() {
                    trace.rows = basis
                        .iter()
                        .map(|(key, _)| Row {
                            key: key.clone(),
                            action: "review",
                            before: self.records.life(key).map(|r| r.number),
                            judgment: false,
                        })
                        .collect();
                }
                // The host supplies the meaning of a vote. The Engine
                // binds it to the same state as all the destinations.
                trace.basis = basis.into();
                for (key, revision) in trace.basis.iter() {
                    if !self
                        .records
                        .life(key)
                        .is_some_and(|life| !life.withdrawn() && life.number == *revision)
                    {
                        let stale = Failure::Stale(key.clone());
                        return (trace, Err(stale));
                    }
                }
                let mut seen = BTreeSet::new();
                edits
                    .into_iter()
                    .map(|edit| {
                        if !edit.permits(false) {
                            return Err(Failure::Denied);
                        }
                        if !seen.insert(edit.key.clone()) {
                            return Err(Failure::Duplicate(edit.key));
                        }
                        if self.judgments.witnessed(&edit.key) {
                            return Err(Failure::Occupied(edit.key));
                        }
                        check(&self.records, edit)
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map(|steps| Plan::Records(steps.into_iter().flatten().collect()))
            }
        };
        (trace, plan)
    }

    fn install_plan(&mut self, _: &Self::Trace, plan: Self::Plan) -> Self::Output {
        match plan {
            Plan::Records(steps) => Installed::Records(
                steps
                    .into_iter()
                    .map(|step| self.records.install(step))
                    .collect(),
            ),
            Plan::Judgment(step) => Installed::Judgment(step.map(|s| self.judgments.install(s))),
        }
    }

    fn record(
        &mut self,
        first: u64,
        trace: Self::Trace,
        result: &Result<Self::Output, Self::Error>,
    ) {
        for (index, row) in trace.rows.into_iter().enumerate() {
            let after = if row.judgment {
                self.judgments.life(&row.key)
            } else {
                self.records.life(&row.key)
            }
            .map(|r| r.number);
            let outcome = match result {
                Err(Failure::Refused(_, Rejected::Conflict(_))) => "conflict",
                Err(_) if trace.conflict => "conflict",
                Err(_) => "refused",
                Ok(_) if after == row.before => "unchanged",
                Ok(_) if after.is_none() => "removed",
                Ok(_) => "accepted",
            };
            if self.decisions.len() == self.limit {
                self.decisions.pop_front();
            }
            self.decisions.push_back(Decision {
                sequence: first + index as u64,
                transaction: first,
                basis: trace.basis.clone(),
                key: row.key,
                cause: trace.cause.clone(),
                action: row.action,
                before: row.before,
                after,
                outcome,
            });
        }
    }
}
