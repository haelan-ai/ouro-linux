// SPDX-License-Identifier: MPL-2.0

//! Check the boundary between opening a watch and following it.
//! A source can divide an opening into several messages. Every row must
//! belong to the subscription before any of that opening is shown.
use super::{Event, Located};
use crate::client::{Collection, ScopedAddress};
use std::collections::BTreeSet;
use std::fmt;

/// One input to the ordered receiver. Only the adapter handles wire
/// encodings, deadlines and connections.
pub enum Frame<R, C> {
    /// A whole snapshot or a subsequent event.
    Message(Event<R, C>),
    /// A piece of the opening, in source order.
    Part {
        /// Newly received rows.
        rows: Vec<R>,
        /// True only on the final part.
        last: bool,
    },
    /// The local wait elapsed. The same connection is still usable.
    Timeout,
    /// No more messages can arrive on this connection.
    End,
}

/// An incomplete opening is private to the receiver.
#[derive(Debug, PartialEq, Eq)]
pub enum Step<R, C> {
    /// Keep reading. No snapshot can be returned yet.
    Buffered,
    /// A caller can retry the same stream without losing any parts.
    TimedOut,
    /// A complete observation is available.
    Ready(Event<R, C>),
}

/// Every fault ends this subscription. Never include a rejected row in
/// the diagnostic. A new connection needs its own opening.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    /// The source stopped or an earlier fault closed the stream.
    Closed,
    /// A change preceded the opening or a second opening arrived.
    Sequence,
    /// A row or condition did not belong to this subscription.
    Scope,
    /// An opening repeated an address.
    Duplicate,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Closed => "the store ended the watch",
            Self::Sequence => "the watch must begin with exactly one complete snapshot",
            Self::Scope => "the event is outside the watch",
            Self::Duplicate => "the watch snapshot repeats an address",
        })
    }
}
impl std::error::Error for Fault {}

enum Stage<R> {
    Waiting,
    Opening {
        rows: Vec<R>,
        seen: BTreeSet<ScopedAddress>,
    },
    Live {
        remaining: Option<u32>,
    },
    Closed,
}

/// An ordered receiver for one subscription. The scope is fixed at
/// construction. A failure drops all buffered rows, including any that
/// were correct, so a suffix can never stand in for a new snapshot.
pub struct Stream<R, C> {
    collection: Option<Collection>,
    stage: Stage<R>,
    condition: std::marker::PhantomData<fn() -> C>,
}

impl<R: Located, C> Stream<R, C> {
    /// Follow a single collection, or the entire disclosed store when
    /// the scope is absent. Only whole-store watches receive conditions.
    pub fn new(collection: Option<Collection>) -> Self {
        Self {
            collection,
            stage: Stage::Waiting,
            condition: std::marker::PhantomData,
        }
    }

    /// Stop reading and discard any incomplete opening.
    pub fn close(&mut self) {
        self.stage = Stage::Closed;
    }

    /// A closed stream must never make another transport request.
    pub fn is_closed(&self) -> bool {
        matches!(self.stage, Stage::Closed)
    }

    /// True only after the record set and every condition from the same
    /// opening arrived. This does not establish that a system is healthy.
    /// An uncounted whole-store opening leaves completeness unknown.
    pub fn opening_complete(&self) -> bool {
        self.pending_conditions() == Some(0)
    }

    /// How many initial reports still have to arrive? Only the complete
    /// record snapshot can supply a count. A closed watch loses it.
    pub fn pending_conditions(&self) -> Option<u32> {
        match self.stage {
            Stage::Live { remaining } => remaining,
            _ => None,
        }
    }

    /// Accept one frame. Timeout is the only interruption that preserves
    /// the opening. Every unsuccessful transition leaves the stream closed.
    pub fn receive(&mut self, frame: Frame<R, C>) -> Result<Step<R, C>, Fault> {
        self.receive_with_count(frame, None)
    }

    /// A source may supply a count of *disclosed* conditions with the
    /// complete snapshot or its final part. Those reports must arrive
    /// before the first live change. An explicit zero is meaningful.
    pub fn receive_with_count(
        &mut self,
        frame: Frame<R, C>,
        count: Option<u32>,
    ) -> Result<Step<R, C>, Fault> {
        use Event::*;
        if self.is_closed() {
            return Err(Fault::Closed);
        }
        if count.is_some()
            && !matches!(
                frame,
                Frame::Message(Snapshot(_)) | Frame::Part { last: true, .. }
            )
        {
            self.close();
            return Err(Fault::Sequence);
        }
        if matches!(frame, Frame::Timeout) {
            return Ok(Step::TimedOut);
        }
        // Take ownership of the previous state. From here, only success
        // can reinstall it or advance to a new state.
        let previous = std::mem::replace(&mut self.stage, Stage::Closed);
        let mut remaining = if self.collection.is_some() {
            if count.is_some_and(|n| n != 0) {
                return Err(Fault::Scope);
            }
            Some(0)
        } else {
            count
        };
        let message = match (previous, frame) {
            (_, Frame::End) => return Err(Fault::Closed),
            (Stage::Waiting, Frame::Message(Snapshot(rows))) => {
                self.check(&rows, &mut BTreeSet::new())?;
                Snapshot(rows)
            }
            (previous @ (Stage::Waiting | Stage::Opening { .. }), Frame::Part { rows, last }) => {
                let (mut prefix, mut seen) = match previous {
                    Stage::Opening { rows, seen } => (rows, seen),
                    _ => (Vec::new(), BTreeSet::new()),
                };
                self.check(&rows, &mut seen)?;
                prefix.extend(rows);
                if !last {
                    self.stage = Stage::Opening { rows: prefix, seen };
                    return Ok(Step::Buffered);
                }
                Snapshot(prefix)
            }
            (Stage::Live { remaining: pending }, Frame::Message(event)) => {
                remaining = match pending {
                    Some(left) if left > 0 => {
                        if !matches!(event, Condition(_)) {
                            return Err(Fault::Sequence);
                        }
                        Some(left - 1)
                    }
                    other => other,
                };
                match &event {
                    Snapshot(_) => return Err(Fault::Sequence),
                    Created(row) | Updated(row) | Deleted(row) => {
                        self.check_scope(&row.location())?
                    }
                    Condition(_) | Cleared(_) if self.collection.is_some() => {
                        return Err(Fault::Scope);
                    }
                    Condition(_) | Cleared(_) => {}
                }
                event
            }
            _ => return Err(Fault::Sequence),
        };
        self.stage = Stage::Live { remaining };
        Ok(Step::Ready(message))
    }

    fn check_scope(&self, key: &ScopedAddress) -> Result<(), Fault> {
        if key.r#type.is_empty()
            || !key.collection().matches_namespace()
            || self
                .collection
                .as_ref()
                .is_some_and(|scope| !key.is_in(scope))
        {
            return Err(Fault::Scope);
        }
        Ok(())
    }

    fn check(&self, rows: &[R], seen: &mut BTreeSet<ScopedAddress>) -> Result<(), Fault> {
        for row in rows {
            let key = row.location();
            self.check_scope(&key)?;
            if !seen.insert(key.into_owned()) {
                return Err(Fault::Duplicate);
            }
        }
        Ok(())
    }
}
