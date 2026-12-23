// SPDX-License-Identifier: MPL-2.0

//! The private journal contains refusals, hidden records and whole
//! batches. Only the Ring can turn one address's part into an answer.
use super::Ring;
use crate::client::navigation::{Action, Entry, Navigation};
use crate::{Address, Change, Event, Right};

impl<'a> Ring<'a> {
    /// Open a read-only investigation at this instant. The view and its
    /// history decisions share an immutable borrow of the same Engine.
    pub fn navigation(&self) -> Navigation<'a> {
        Navigation::live(Self::new(self.state, self.origin))
    }
}

impl Ring<'_> {
    pub(crate) fn entries<'a>(&'a self, key: &'a Address) -> impl Iterator<Item = Entry> + 'a {
        // History includes former occupants, even after removal. A grant
        // to track the present revision alone never grants this access.
        let allowed = self.disclosure(key).visible() && self.holds(&Right::History(key.clone()));
        allowed
            .then(|| self.state.changes(key))
            .into_iter()
            .flatten()
            .filter_map(move |event| self.entry(key, event))
    }

    fn entry(&self, key: &Address, event: &Event) -> Option<Entry> {
        // Only installed effects enter the index. Also check the decision
        // here so a refusal can never be presented as a past value.
        event.decision.ok()?;
        let (action, body) = match &event.change {
            Change::Put { record, .. } | Change::Edit { record, .. } => {
                (Action::Write, Some(record))
            }
            Change::Configure(batch) => {
                let record = batch.iter().find(|r| &r.address == key)?;
                (Action::Configure, Some(record))
            }
            Change::Ask(record) => (Action::Ask, Some(record)),
            Change::Answer { report, .. } => (Action::Answer, Some(report)),
            Change::Define(_) | Change::Publish(_) => (Action::Publish, None),
            Change::Claim(_) | Change::Relinquish(_) | Change::Revoke(..) => {
                (Action::Ownership, None)
            }
            Change::Recover { .. } => (Action::Recover, None),
            Change::Hold(_) => (Action::Hold, None),
            Change::Finish(_) => (Action::Finish, None),
            Change::Withdraw(_) => (Action::Withdraw, None),
            Change::Remove(_) => (Action::Remove, None),
            Change::Grant(..) | Change::Enroll(_) | Change::Advance(_) => return None,
        };
        if body.is_some_and(|r| &r.address != key) {
            return None;
        }
        // Only the admitted answer names its question. Similar addresses
        // and matching IDs are insufficient evidence of this relationship.
        let access = self.disclosure(key);
        let request = match &event.change {
            Change::Answer { request, .. }
                if self.reveals_link(access, key, request) && self.outcome(request).is_some() =>
            {
                Some(request.clone())
            }
            _ => None,
        };
        Some(Entry {
            action,
            cause: event.cause.clone(),
            request,
            reading: body.map(|r| self.project(r)),
        })
    }
}

impl Ring<'_> {
    /// Search the same projections as live reading and address history.
    /// Historical addresses include removed records. Hidden addresses,
    /// denied proposals and undisclosed fields cannot advance a page.
    pub fn search(
        &self,
        query: &crate::client::search::Query,
        skip: usize,
        limit: usize,
    ) -> Option<crate::client::search::Page> {
        use crate::client::{
            ScopedAddress,
            search::{Document, Scope, Source},
        };
        let key = |a: &Address| {
            ScopedAddress::new(
                crate::foundation::record::names::namespace(&a.type_name),
                &a.type_name,
                &a.id,
            )
        };
        let mut result = query.page(skip, limit)?;
        if query.scope != Scope::History {
            for row in self.view().records() {
                let a = row.address();
                let revision = self.status(a).map(|s| s.version.number());
                if !result.visit(&key(a), Source::Live(revision), &Document::from(row)) {
                    return Some(result.finish());
                }
            }
        }
        if query.scope != Scope::Live {
            for a in self.state.historical_addresses() {
                let k = key(a);
                if !query.selects(&k) {
                    continue;
                }
                for (i, entry) in self.entries(a).enumerate() {
                    if let Some(row) = entry.reading
                        && !result.visit(&k, Source::Entry(i as u64 + 1), &Document::from(&row))
                    {
                        return Some(result.finish());
                    }
                }
            }
        }
        Some(result.finish())
    }
}
