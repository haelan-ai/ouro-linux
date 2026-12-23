// SPDX-License-Identifier: MPL-2.0

//! A condition is a judgment with a responsible writer. Its readers
//! receive a typed event. Its revision and retirement follow exactly the
//! same rules as other records.
use super::{
    Cause, Condition, Edit, Event, Expect, Inventory, Key, Mutation, Phase, Removal, Result, State,
    Stored, Transition, Writer, failure,
};
use crate::{names, utc};
use std::time::SystemTime;

fn key(namespace: &str, name: &str) -> Key {
    Key::new(
        namespace,
        &format!("{namespace}.{}", names::CONDITIONS),
        name,
    )
}

impl Inventory {
    pub(crate) fn judgments(&self) -> impl Iterator<Item = &Condition> {
        self.engine.judgments().values().map(|row| &row.spec.0)
    }

    pub(crate) fn condition(&self, ns: &str, name: &str) -> Option<&Condition> {
        self.engine
            .judgments()
            .get(&key(ns, name))
            .map(|row| &row.spec.0)
    }
}

impl State {
    // A change of explanation or writer can advance the revision without
    // changing how long the condition has held.
    pub(crate) fn report_condition(
        &mut self,
        writer: Writer,
        namespace: &str,
        name: &str,
        status: bool,
        reason: &str,
        source: &[String],
    ) -> Result<Condition> {
        let since = match self.records.condition(namespace, name) {
            Some(old) if old.status == status => old.since.clone(),
            _ => utc(SystemTime::now()),
        };
        let report = Condition {
            namespace: namespace.into(),
            name: name.into(),
            status,
            reason: reason.into(),
            since,
            source: source.to_vec(),
        };
        self.publish_condition(writer, report.clone())?;
        Ok(report)
    }

    pub(crate) fn publish_condition(&mut self, writer: Writer, report: Condition) -> Result<()> {
        let key = key(&report.namespace, &report.name);
        let records = &mut self.records;
        if records
            .engine
            .judgments()
            .get(&key)
            .is_some_and(|row| row.spec.0 == report && row.spec.1 == writer)
        {
            return Ok(());
        }
        let proposal = Mutation::Write {
            value: Stored {
                key: key.clone(),
                spec: (report, writer),
                version: 0,
                phase: Phase::Active,
                finalizers: Vec::new(),
            },
            expected: Expect::Report,
            expires_at: None,
        };
        let step = records
            .engine
            .judge(
                Cause::Writer(writer).describe(),
                Edit::service(
                    key,
                    "condition",
                    proposal,
                    protocol::enforcement::Service::Judgment,
                ),
            )
            .map_err(failure)?;
        if let Some(Transition::Created(row) | Transition::Updated(row)) = step {
            self.notify(Event::Condition(row.spec.0));
        }
        Ok(())
    }

    // Disconnect only clears judgments this writer still stands behind.
    pub(crate) fn clear_conditions(&mut self, writer: Writer) {
        let keys: Vec<_> = self
            .records
            .engine
            .judgments()
            .values()
            .filter(|row| row.spec.1 == writer)
            .map(|row| (row.key.clone(), row.version))
            .collect();
        for (key, version) in keys {
            let records = &mut self.records;
            let deleted = records
                .engine
                .judge(
                    Cause::Release(writer).describe(),
                    Edit::service(
                        key,
                        "clear",
                        Mutation::Withdraw(version, Removal::WhenClear),
                        protocol::enforcement::Service::Judgment,
                    ),
                )
                .expect("current condition under the store lock");
            if let Some(Transition::Deleted(row)) = deleted {
                self.notify(Event::Cleared(row.spec.0));
            }
        }
    }
}
