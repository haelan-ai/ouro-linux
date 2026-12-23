// SPDX-License-Identifier: MPL-2.0

//! The Ring's decision for one address. All representations use the same
//! rule for stale writes, restoration, withdrawal and cleanup. A decision
//! owns a proposed revision. Only the Engine can install it.
use crate::Phase;
use crate::engine::records::{Entry, Expect, Mutation, Records, Rejected, Removal};
use std::collections::BTreeMap;

// This metadata is private. A transport may show the labels but never
// treats their spelling as evidence of who can finish the work.
#[derive(Clone)]
pub(crate) struct Life<H> {
    pub(crate) number: u64,
    pub(crate) expires_at: Option<u64>,
    pub(crate) recovered: bool,
    withdrawal: Option<Removal>,
    pub(crate) holders: BTreeMap<String, H>,
}

impl<H> Life<H> {
    pub(crate) fn vacant(number: u64) -> Self {
        Self {
            number,
            expires_at: None,
            recovered: false,
            withdrawal: None,
            holders: BTreeMap::new(),
        }
    }

    pub(crate) fn phase(&self, now: u64, writer_current: bool) -> Phase {
        if self.withdrawal.is_some() {
            Phase::Withdrawn
        } else if !writer_current {
            Phase::WriterGone
        } else if self.expires_at.is_some_and(|end| now >= end) {
            Phase::Expired
        } else {
            Phase::Live
        }
    }

    pub(crate) fn withdrawn(&self) -> bool {
        self.withdrawal.is_some()
    }

    fn advance(&mut self) -> Result<(), Rejected> {
        self.number = self.number.checked_add(1).ok_or(Rejected::Exhausted)?;
        Ok(())
    }
}

// A departure can carry the final metadata. It can never install another
// value in the same step.
pub(crate) enum Update<R> {
    Metadata,
    Write(R),
    Remove,
}

// Only the decision procedure can construct this value. Only installation
// consumes it. It never escapes the host's exclusive transition.
pub(crate) struct Admitted<R: Entry, H> {
    key: R::Key,
    update: Update<R>,
    life: Life<H>,
}

impl<R: Entry, H> Admitted<R, H> {
    pub(crate) fn key(&self) -> &R::Key {
        &self.key
    }

    pub(crate) fn consume(self) -> (R::Key, Life<H>, Update<R>) {
        (self.key, self.life, self.update)
    }
}

impl<R: Entry, H: Clone + Eq> Records<R, H> {
    pub(crate) fn admit(
        &self,
        key: &R::Key,
        change: Mutation<R, H>,
    ) -> Result<Admitted<R, H>, Rejected> {
        // 1. Compare the revision before examining an obligation. An old
        // receipt for the same address cannot refer to the current holder.
        let current = self.life(key);
        let expected = match &change {
            Mutation::Write { expected, .. } => *expected,
            Mutation::Hold(v, ..)
            | Mutation::Finish(v, ..)
            | Mutation::Withdraw(v, _)
            | Mutation::Remove(v) => Expect::Version(*v),
        };
        match expected {
            Expect::Unseen if self.witnessed(key) => return Err(Rejected::Occupied),
            Expect::Vacant if current.is_some() => return Err(Rejected::Occupied),
            Expect::Version(v) => {
                let number = current.ok_or(Rejected::Absent)?.number;
                if v != number {
                    return Err(Rejected::Conflict(number));
                }
            }
            _ => {}
        }

        // 2. Work on a private candidate. Neither a refusal nor a failed
        // increment can alter the installed body or its cleanup obligations.
        let mut life = self.previous(key);
        let mut update = Update::Metadata;
        match change {
            Mutation::Write {
                value: body,
                expires_at,
                ..
            } => {
                if body.key() != key || body.name().is_none() {
                    return Err(Rejected::WrongAddress);
                }
                if life.withdrawal.is_some() {
                    return Err(Rejected::Withdrawn);
                }
                life.advance()?;
                life.expires_at = expires_at;
                life.recovered = matches!(expected, Expect::Unseen);
                update = Update::Write(body);
            }
            Mutation::Hold(_, label, actor) => {
                if life.withdrawal.is_some() {
                    return Err(Rejected::Withdrawn);
                }
                if let Some(owner) = life.holders.get(&label) {
                    return Err(if owner == &actor {
                        Rejected::Held
                    } else {
                        Rejected::WrongHolder
                    });
                }
                life.advance()?;
                life.holders.insert(label, actor);
            }
            Mutation::Finish(_, label, actor) => {
                let owner = life.holders.get(&label).ok_or(Rejected::Unheld)?;
                if owner != &actor {
                    return Err(Rejected::WrongHolder);
                }
                let removal = life.withdrawal.ok_or(Rejected::Active)?;
                life.advance()?;
                life.holders.remove(&label);
                if removal == Removal::WhenClear && life.holders.is_empty() {
                    update = Update::Remove;
                }
            }
            Mutation::Withdraw(_, removal) => {
                if life.withdrawal.is_some() {
                    return Err(Rejected::Withdrawn);
                }
                if removal == Removal::WhenClear && life.holders.is_empty() {
                    update = Update::Remove;
                } else {
                    life.advance()?;
                    life.withdrawal = Some(removal);
                }
            }
            Mutation::Remove(_) => {
                if life.withdrawal.is_none() {
                    return Err(Rejected::Active);
                }
                if !life.holders.is_empty() {
                    return Err(Rejected::Pending);
                }
                update = Update::Remove;
            }
        }
        Ok(Admitted {
            key: key.clone(),
            update,
            life,
        })
    }
}
