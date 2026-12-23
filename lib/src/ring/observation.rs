// SPDX-License-Identifier: MPL-2.0

//! A gardener needs the view they may act on now. The steward may also
//! need every intervening attempt. Those are different questions. A watch
//! compares two authorized snapshots. The private journal retains the attempts.
use super::disclosure::Difference;
use super::{Origin, Reading, Refusal, Ring, View};
use crate::{Address, Status};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

type Projection<'a> = (Option<&'a Reading>, Option<&'a Status>);

/// The newly disclosed information for one changed address. Both fields
/// can disappear together. A reader without tracking permission cannot
/// distinguish removal from loss of visibility.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Notice {
    /// An address present in at least one of the two authorized snapshots.
    pub address: Address,
    /// The new live reading, filtered exactly as in [Ring::view].
    pub reading: Option<Reading>,
    /// Lifecycle information, only with visibility and tracking grants.
    pub status: Option<Status>,
}

impl Notice {
    pub(crate) fn projected(address: &Address, value: Option<Projection<'_>>) -> Self {
        let (reading, status) = value.unwrap_or_default();
        Self {
            address: address.clone(),
            reading: reading.cloned(),
            status: status.cloned(),
        }
    }
}

struct Snapshot {
    view: View,
    tracked: BTreeMap<Address, Status>,
}

impl Snapshot {
    fn capture(ring: &Ring<'_>) -> Self {
        // One immutable borrow covers both queries. A withdrawn record may
        // still be visible to a participant responsible for its cleanup.
        let view = ring.view();
        let tracked = ring
            .state
            .revisions
            .keys()
            .filter_map(|key| ring.status(key).map(|s| (key.clone(), s)))
            .collect();
        Self { view, tracked }
    }

    fn keys(&self) -> impl Iterator<Item = &Address> {
        self.view
            .records()
            .map(Reading::address)
            .chain(self.tracked.keys())
    }

    fn at(&self, key: &Address) -> Option<Projection<'_>> {
        let pair = (self.view.get(key), self.tracked.get(key));
        (pair.0.is_some() || pair.1.is_some()).then_some(pair)
    }

    fn changes_since<T>(
        &self,
        old: &Self,
        emit: impl Fn(&Address, Difference<Projection<'_>>) -> T,
    ) -> Vec<T> {
        // Compare only what these two snapshots disclose. A private link,
        // a refusal and an unrelated write cannot add an address or a gap
        // in a sequence number. Include old keys so losses appear once.
        let keys: BTreeSet<_> = self.keys().chain(old.keys()).collect();
        keys.into_iter()
            .filter_map(|key| {
                let change = Difference::between(old.at(key).as_ref(), self.at(key))?;
                Some(emit(key, change))
            })
            .collect()
    }
}

/// The last authorized snapshot for a fixed participant chain. Intermediate
/// changes can coalesce between polls. A watch stores no credentials and
/// conveys no permission to submit changes.
pub struct Watch {
    engine: Arc<()>,
    names: Vec<String>,
    last: Snapshot,
}

impl Ring<'_> {
    // Authenticate every supplied credential again, even when a different
    // engine enrolled someone with the same name.
    fn participants(&self) -> Result<Vec<String>, Refusal> {
        let Origin::Call(chain, _) = self.origin else {
            return Err(Refusal::Denied);
        };
        if chain.is_empty() {
            return Err(Refusal::Denied);
        }
        chain
            .iter()
            .map(|id| {
                self.state
                    .principal(id)
                    .map(|_| id.name().to_owned())
                    .ok_or(Refusal::Denied)
            })
            .collect()
    }

    /// Begin with a complete filtered snapshot. Call [Watch::poll] using
    /// the same credentials to discover subsequent visible differences.
    pub fn watch(&self) -> Result<Watch, Refusal> {
        Ok(Watch {
            engine: self.state.instance.clone(),
            names: self.participants()?,
            last: Snapshot::capture(self),
        })
    }
}

impl Watch {
    /// The live view at creation or at the last successful poll.
    pub fn view(&self) -> &View {
        &self.last.view
    }

    /// The corresponding status if this chain could track the address.
    pub fn status(&self, address: &Address) -> Option<&Status> {
        self.last.tracked.get(address)
    }

    /// Recheck the current permissions. Return one notice per changed address
    /// in address order, then retain the new snapshot. A failed poll leaves
    /// the previous snapshot intact. No journal position crosses this API.
    pub fn poll(&mut self, ring: &Ring<'_>) -> Result<Vec<Notice>, Refusal> {
        self.advance(ring, |key, change| {
            let current = match change {
                Difference::Appeared(pair) | Difference::Changed(pair) => Some(pair),
                Difference::Lost => None,
            };
            Notice::projected(key, current)
        })
    }

    // Include rows that can still be tracked after the reading expires.
    pub(crate) fn opening(&self) -> Vec<Notice> {
        let keys: BTreeSet<_> = self.last.keys().collect();
        keys.into_iter()
            .map(|address| Notice::projected(address, self.last.at(address)))
            .collect()
    }

    // Supply differences only after both views have passed disclosure.
    // The caller decides how to represent them for the reader.
    pub(crate) fn advance<T>(
        &mut self,
        ring: &Ring<'_>,
        emit: impl Fn(&Address, Difference<Projection<'_>>) -> T,
    ) -> Result<Vec<T>, Refusal> {
        if !Arc::ptr_eq(&self.engine, &ring.state.instance) || self.names != ring.participants()? {
            return Err(Refusal::Denied);
        }
        let next = Snapshot::capture(ring);
        let changes = next.changes_since(&self.last, emit);
        self.last = next;
        Ok(changes)
    }
}
