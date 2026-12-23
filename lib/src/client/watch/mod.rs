// SPDX-License-Identifier: MPL-2.0

//! A visitor checks a tray in the morning and again at noon. A gardener
//! stays beside it the whole time. They can agree on where the tray is now
//! and still give different answers about whether it moved.
//!
//! [Observe] lets a consumer handle both sources without mistaking a
//! [sample](Samples) for an [ordered stream](Stream). The first answer
//! replaces the reader's previous record set. Subsequent answers describe
//! visible changes. Neither direction grants access to undisclosed data.
mod samples;
mod stream;

pub use samples::Samples;
pub use stream::{Fault, Frame, Step, Stream};

use super::Located;
use crate::ring::disclosure::Difference;

/// What can be learned about the interval between two reads?
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivery {
    /// The reader sees the net difference between successive observations.
    Sampled,
    /// The reader sees disclosed events in delivery order until the
    /// connection ends. Reopening starts a new observation interval.
    Ordered,
}

/// What a single reader learns. Creation and deletion here describe
/// visibility. Gaining access to a retained row can look like creation.
/// A writer's journal is a separate source of evidence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Event<R, C> {
    /// The complete opening set of disclosed rows, possibly empty.
    /// Discard any conditions from the previous subscription. Sources
    /// that report conditions deliver them separately after the rows.
    Snapshot(Vec<R>),
    /// A row came into view.
    Created(R),
    /// A visible row changed, possibly at the same stored revision.
    Updated(R),
    /// Forget this address. The source may supply a permitted receipt
    /// even when the reader never received the contents.
    Deleted(R),
    /// A condition became visible or changed.
    Condition(C),
    /// Remove a previously visible condition.
    Cleared(C),
}

impl<R, C> Event<R, C> {
    /// Classify a change *after* disclosure. The source supplies a
    /// projection for each visible value and a safe receipt for a loss.
    /// Use this on the sending side only. Never collapse already ordered
    /// notifications while delivering them to a consumer.
    pub fn from_difference<T>(
        difference: Difference<T>,
        project: impl FnOnce(Option<T>) -> R,
    ) -> Self {
        match difference {
            Difference::Appeared(value) => Self::Created(project(Some(value))),
            Difference::Changed(value) => Self::Updated(project(Some(value))),
            Difference::Lost => Self::Deleted(project(None)),
        }
    }
}

/// One observation returns a batch. An ordered source can deliver one
/// event at a time. A sampled source can report several changed addresses
/// together or succeed with an empty batch when nothing visible changed.
///
/// The context supplies the evidence needed for each call. A local sample
/// takes a freshly authenticated Ring. A bound connection already identifies
/// its caller and uses the default unit context.
pub trait Observe<Context = ()> {
    /// An addressable record, receipt or reading with status.
    type Row: Located;
    /// Additional reports supplied by this source, if any.
    type Condition;
    /// The source retains its own refusal and transport errors.
    type Error;
    /// Iterate in the order supplied, without losing batch boundaries.
    type Batch: IntoIterator<Item = Event<Self::Row, Self::Condition>>;
    /// Describes which changes the consumer can expect to receive.
    const DELIVERY: Delivery;

    /// Obtain the opening snapshot or the next visible changes.
    fn observe(&mut self, context: Context) -> Result<Self::Batch, Self::Error>;
}
