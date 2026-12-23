// SPDX-License-Identifier: MPL-2.0

//! A delegation is only as current as the records that vouched for it.
//! Keep their identities and revisions, never their bodies. Changing one
//! requires a fresh request, even if its replacement is more permissive.
use super::{Key, State, authority};
use crate::server::{AGENT, GRANT, ON_BEHALF, OnBehalf};
use std::time::Instant;
use tonic::Request;

#[derive(Clone, Default)]
pub(in crate::server) struct Evidence {
    pins: Vec<(Key, u64, Source)>,
}

#[derive(Clone, Copy)]
enum Source {
    Record,
    Configuration,
    Running(crate::request::Identity),
}

impl Evidence {
    // Pin before resolving permissions. A concurrent replacement between
    // resolution and projection then fails the revision check as well.
    pub(in crate::server) fn capture<R>(state: &State, request: &Request<R>) -> Option<Self> {
        let mut evidence = Self::default();
        let mut require = |key: Key, source| {
            let version = state.records.get(&key)?.version;
            evidence.pins.push((key, version, source));
            Some(())
        };
        if let Some(address) = authority::single(request, AGENT).ok()? {
            require(crate::links::key(address)?, Source::Configuration)?;
        }
        if let Some(vouch) = authority::single(request, ON_BEHALF).ok()? {
            match OnBehalf::parse(vouch)? {
                OnBehalf::Node => {}
                OnBehalf::Grant(id) => require(Key::of(GRANT, &id), Source::Record)?,
                OnBehalf::Intent(key) => {
                    let admission = *state.asked.get(&key)?.identity();
                    require(key, Source::Running(admission))?;
                }
                OnBehalf::Document(key) => {
                    let schema = Key::new(
                        key.namespace(),
                        &format!("{}.schema", key.r#type),
                        "default",
                    );
                    require(key, Source::Configuration)?;
                    require(schema, Source::Record)?;
                }
            }
        }
        evidence.current(state).then_some(evidence)
    }

    pub(in crate::server) fn current(&self, state: &State) -> bool {
        self.pins.iter().all(|(key, version, source)| {
            let record = match source {
                Source::Record => state.records.get(key),
                Source::Configuration => {
                    if !matches!(state.intents.get(&key.collection()), Some(None)) {
                        return false;
                    }
                    state.records.get(key)
                }
                // The listener checked the assignment on admission. The
                // same running request must still have its original owner,
                // claim generation, result owner and unexpired lifetime.
                Source::Running(admission) => {
                    if state
                        .asked
                        .get(key)
                        .is_none_or(|pending| pending.identity() != admission)
                    {
                        return false;
                    }
                    state.delegated_at(key, Instant::now(), |_| true)
                }
            };
            record.is_some_and(|r| r.version == *version && r.phase == crate::Phase::Active)
        })
    }
}
