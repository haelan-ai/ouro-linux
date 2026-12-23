// SPDX-License-Identifier: MPL-2.0

//! Sampling needs fresh authority each time. The first call binds the
//! reader to one Engine and one participant chain. Subsequent calls use
//! the Ring's existing watch, including its private lifecycle projection.
use super::{Delivery, Event, Observe};
use crate::client::{Located, ScopedAddress};
use crate::{Notice, Refusal, Ring, Watch};
use std::borrow::Cow;
use std::convert::Infallible;

impl Located for Notice {
    fn location(&self) -> Cow<'_, ScopedAddress> {
        Cow::Owned(ScopedAddress::of(&self.address.type_name, &self.address.id))
    }
}

/// A succession of complete, authorized observations. Record status
/// can remain visible to a tracker after a live reading disappears.
/// The opening includes those status-only addresses too.
#[derive(Default)]
pub struct Samples {
    watch: Option<Watch>,
}

impl Observe<&Ring<'_>> for Samples {
    type Row = Notice;
    type Condition = Infallible;
    type Error = Refusal;
    type Batch = Vec<Event<Notice, Infallible>>;
    const DELIVERY: Delivery = Delivery::Sampled;

    fn observe(&mut self, ring: &Ring<'_>) -> Result<Self::Batch, Refusal> {
        if let Some(active) = &mut self.watch {
            // Classify what appeared, changed or left the view. The Ring
            // has already removed anything this reader may not see.
            return active.advance(ring, |address, difference| {
                Event::from_difference(difference, |value| Notice::projected(address, value))
            });
        }
        let watch = ring.watch()?;
        let first = Event::Snapshot(watch.opening());
        self.watch = Some(watch);
        Ok(vec![first])
    }
}
