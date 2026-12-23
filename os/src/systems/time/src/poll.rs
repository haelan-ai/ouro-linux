// SPDX-License-Identifier: MPL-2.0

//! The inputs and the result of one clock poll. The network runs on
//! another thread, so an edit can overtake a reply.

use std::{net::IpAddr, sync::Arc, time::Duration};

use config::{Document, schema::Name};
use store::{Key, Phase, Record, Written};

use crate::{NAMESPACE, SYNC, configured};

pub const SYNC_STATE: &str = "time.Sync.v1.state";

/// The clock's state, described.
pub const SYNCED: config::schema::Described = config::schema::Described::new(
    SYNC_STATE,
    "the node's clock as SNTP keeps it: the server asked, its offset, and whether it's synchronized",
    SYNC_FIELDS,
);

/// What the poller was asked to use, including the servers waiting for DNS.
#[derive(Debug, PartialEq, Eq)]
pub struct Servers {
    names: Vec<String>,
    usable: Vec<String>,
    source: String,
    version: Option<u64>,
    verified: bool,
}

impl Servers {
    /// Keep the server list as given and ask only IP addresses until DNS is ready.
    pub fn new(
        names: Vec<String>,
        source: String,
        resolvable: bool,
        record: Option<&Record>,
    ) -> Self {
        // The owner may expand expressions or retain an earlier accepted
        // value. Only an exact match proves which revision supplied a poll.
        let verified = record.is_some_and(|r| {
            r.phase == Phase::Active
                && r.version > 0
                && r.key == Key::only(SYNC)
                && r.key.to_string() == source
                && Document::from_record(NAMESPACE, SYNC, &r.spec)
                    .filter(|d| !config::expression::has_expressions(&d.spec))
                    .and_then(|d| configured(&[d]))
                    .as_ref()
                    == Some(&names)
        });
        let usable = names
            .iter()
            .filter(|s| resolvable || s.parse::<IpAddr>().is_ok())
            .cloned()
            .collect();
        Self {
            names,
            usable,
            source,
            version: record.map(|r| r.version),
            verified,
        }
    }

    /// The subset the network can currently ask.
    pub fn usable(&self) -> &[String] {
        &self.usable
    }
}

/// A successful step adjusts the clock. Only a subsequent poll can
/// measure the result of that adjustment.
pub struct Poll {
    pub fields: Vec<(Name, String)>,
    pub delay: Duration,
    pub stepped: bool,
}

/// The last completed poll and the inputs for the next one.
#[derive(Default)]
pub struct Polls {
    current: Option<Arc<Servers>>,
    sequence: u64,
    report: Option<(Written, bool)>,
}

impl Polls {
    /// Schedule immediately on a change, including a new revision naming
    /// the same servers. An unrelated reconciliation leaves the poll alone.
    pub fn configure(&mut self, servers: Servers) -> Option<Arc<Servers>> {
        if self.current.as_deref() == Some(&servers) {
            return None;
        }
        if self.current.as_ref().and_then(|old| old.version) != servers.version {
            self.sequence = 0;
        }
        let current = Arc::new(servers);
        self.current = Some(Arc::clone(&current));
        self.report = None;
        Some(current)
    }

    /// A superseded poll must never correct the clock, even if the
    /// servers have changed back to the original names in the meantime.
    pub fn complete(
        &mut self,
        asked: &Arc<Servers>,
        finish: impl FnOnce() -> Poll,
    ) -> Option<Duration> {
        if !Arc::ptr_eq(self.current.as_ref()?, asked) {
            return None;
        }
        let mut poll = finish();
        let synced = poll
            .fields
            .iter()
            .any(|(field, value)| SYNCED.name(*field) == "synced" && value == "1");
        poll.fields.extend(
            asked
                .names
                .iter()
                .map(|s| (config::field!(SYNCED, "servers"), s.clone())),
        );
        if !poll.stepped
            && asked.verified
            && !asked.usable.is_empty()
            && let Some(revision) = asked.version
            && let Some(next) = self.sequence.checked_add(1)
        {
            self.sequence = next;
            poll.fields
                .push((config::field!(SYNCED, "observation"), next.to_string()));
            poll.fields
                .push((config::field!(SYNCED, "revision"), revision.to_string()));
        }
        self.report = Some((SYNCED.write(&poll.fields, &asked.source), synced));
        Some(poll.delay)
    }

    /// State and the condition it determines, from the same poll.
    pub fn report(&self) -> Option<&(Written, bool)> {
        self.report.as_ref()
    }
}

/// How to interpret the clock state and what an anonymized export may carry.
pub const SYNC_MARKS: &[(&str, config::schema::Mark, &str)] = {
    use config::schema::Mark;
    &[
        ("synced", Mark::Confirms, "1"),
        ("synced", Mark::Shareable, "yes"),
        ("stratum", Mark::Shareable, "yes"),
        ("server", Mark::Shareable, "stand-in hostname"),
        ("address", Mark::Shareable, "stand-in address"),
        // How a console shows it, on its line.
        ("synced", Mark::Shown, "yes"),
        ("synced", Mark::Good, "1"),
        ("synced", Mark::Bad, "0"),
        ("server", Mark::Shown, "yes"),
        ("offset", Mark::Shown, "yes"),
        ("offset", Mark::Unit, "s"),
    ]
};

const SYNC_FIELDS: &[config::schema::Observed] = {
    use config::schema::{
        Nature::{Fact, Measurement},
        Observed, Shape,
    };
    const fn field(
        name: &'static str,
        shape: Shape,
        nature: config::schema::Nature,
        description: &'static str,
    ) -> Observed {
        Observed {
            name,
            shape,
            nature,
            description,
        }
    }
    &[
        field(
            "synced",
            Shape::Integer { min: 0, max: 1 },
            Fact,
            "1 once the clock is within 128 ms of a server's",
        ),
        field(
            "server",
            Shape::Text,
            Fact,
            "the server that answered, as config or the lease named it",
        ),
        field(
            "address",
            Shape::Text,
            config::schema::Nature::Defined(
                config::foundation::standard::ADDRESS,
                config::foundation::Comparison::Sample,
            ),
            "that server's address, which moves on its own when its name has several",
        ),
        field(
            "offset",
            Shape::Text,
            Measurement,
            "how far the server's clock was ahead of this one, in seconds",
        ),
        field(
            "delay",
            Shape::Text,
            Measurement,
            "the round trip to the server, in seconds",
        ),
        field(
            "stratum",
            Shape::Integer { min: 0, max: 16 },
            Fact,
            "how many steps the server is from a reference clock",
        ),
        field(
            "servers",
            Shape::List(&Shape::Text),
            Fact,
            "a server it asks, one line each",
        ),
        config::observation::OBSERVATION,
        config::observation::REVISION,
    ]
};
