// SPDX-License-Identifier: MPL-2.0

//! Registration and delivery share the same lock as mutation. An
//! unauthorized update must never occupy space in a reader's queue.
//! Otherwise hidden activity could still disconnect a slow reader.
use super::{Collection, Event, Key, State, Watch, configuration, described, sensitive};
use std::sync::Arc;

impl State {
    pub(super) fn shape(&self, collection: &Collection) -> yaml::Value {
        match self.published.shape(collection) {
            Some(Some(shape)) => shape.clone(),
            _ => yaml::Value::Map(vec![(
                "fields".to_owned(),
                yaml::Value::List(vec![described::source_field()]),
            )]),
        }
    }

    pub(super) fn masks(
        &mut self,
        configuration: configuration::Bindings,
    ) -> Arc<sensitive::Sensitive> {
        Arc::clone(self.sensitive.get_or_insert_with(|| {
            Arc::new(sensitive::Sensitive::using(
                configuration,
                self.records.values(),
            ))
        }))
    }

    // Take the senders out while readers borrow the rest of the state.
    // No blocking sends or callbacks into the store are allowed here.
    fn deliver_to(&mut self, mut send: impl FnMut(&mut State, &mut Watch) -> bool) {
        let mut watches = std::mem::take(&mut self.watches);
        watches.retain_mut(|watch| send(self, watch));
        self.watches = watches;
    }

    pub(super) fn broadcast(&mut self, mut event: Event, key: Option<&Key>) {
        // A secret never enters a general snapshot or stream. Only a
        // subscriber to that exact type can hear that it went away.
        let secret = key
            .map(Key::collection)
            .filter(|c| self.secrets.contains(c));
        if secret.is_some() {
            let Event::Deleted(record) = &mut event else {
                return;
            };
            record.spec = Vec::new();
        }
        self.deliver_to(|state, watch| {
            if watch
                .reader
                .as_mut()
                .is_some_and(|r| r.expired(state, &watch.events))
            {
                return false;
            }
            let follows = match (&watch.collection, key) {
                (None, _) => secret.is_none(),
                (Some(c), Some(k)) => k.is_in(c),
                (Some(_), None) => false,
            };
            if !follows {
                return true;
            }
            let projected = match &mut watch.reader {
                Some(reader) => reader.project(state, &event),
                None => Some(event.clone()),
            };
            projected.is_none_or(|shown| watch.events.try_send(shown).is_ok())
        });
    }

    // A change of writer or class can change the view of a record whose
    // body did not change. This includes a link in a different collection.
    pub(super) fn refresh_views(&mut self) {
        self.deliver_to(|state, watch| {
            watch.reader.as_mut().is_none_or(|reader| {
                !reader.expired(state, &watch.events)
                    && reader.refresh(state, watch.collection.as_ref(), &watch.events)
            })
        });
    }
}
