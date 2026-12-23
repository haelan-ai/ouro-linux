// SPDX-License-Identifier: MPL-2.0

//! Project the authorized records first. Traversing a private edge and then
//! hiding its label would still reveal that two visible records are connected.
mod policy;
pub use policy::{Difference, Disclosure, Reader, Subject};

use super::{Right, Ring};
use crate::{Address, Record, RequestStage, Value};
use std::collections::{BTreeMap, VecDeque};

/// Disclose a stage only for the requested reservation. The system must
/// establish identity, ownership, freshness and both disclosure decisions
/// at one instant. A client-supplied address is only a lookup key.
pub fn request_stage<K: Eq>(
    expected: &K,
    actual: &K,
    input: bool,
    output: bool,
    stage: Option<RequestStage>,
) -> Option<RequestStage> {
    stage.filter(|_| expected == actual && input && output)
}

/// A filtered reading can omit private fields or links. Treating it as a
/// complete replacement would silently discard data the reader never saw.
///
/// ```compile_fail
/// fn replace(reading: ouro::Reading) {
///     ouro::Change::put(reading);
/// }
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reading(Record);

impl Reading {
    /// The address of the record this reading describes.
    pub fn address(&self) -> &Address {
        &self.0.address
    }

    /// Only the fields and links disclosed to the reader.
    pub fn fields(&self) -> &BTreeMap<String, Value> {
        &self.0.fields
    }

    /// The visible members. Other members may exist.
    pub fn members(&self) -> impl Iterator<Item = &Address> {
        self.0.members()
    }
}

/// A detached snapshot. Revocation applies to subsequent queries and writes.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct View(BTreeMap<Address, Reading>);

impl View {
    /// Return the reading if visible. Missing and hidden addresses both return `None`.
    pub fn get(&self, address: &Address) -> Option<&Reading> {
        self.0.get(address)
    }

    /// Iterate over visible records in address order.
    pub fn records(&self) -> impl Iterator<Item = &Reading> {
        self.0.values()
    }

    /// Each reachable address occurs once, even when rooms share a member
    /// or a cycle leads back to a system already visited.
    pub fn below(&self, root: &Address) -> Self {
        let mut result = BTreeMap::new();
        // The queue contains only addresses reached through the filtered view. A
        // room may lead back to itself or share a valve with another room. The
        // result map doubles as the visited set.
        let mut queue = VecDeque::from([root.clone()]);
        while let Some(key) = queue.pop_front() {
            if result.contains_key(&key) {
                continue;
            }
            if let Some(record) = self.get(&key) {
                queue.extend(record.members().cloned());
                result.insert(key, record.clone());
            }
        }
        Self(result)
    }
}

impl Ring<'_> {
    pub(super) fn disclosure(&self, key: &Address) -> Disclosure {
        Disclosure::new(
            self.holds(&Right::See(key.clone())),
            self.holds(&Right::Inspect(key.clone())),
            self.holds(&Right::Track(key.clone())),
        )
    }

    // Use one field check for ordinary reads, watched snapshots and
    // samples. Callers also require visibility and record inspection.
    fn field_allowed(
        &self,
        access: Disclosure,
        address: &Address,
        field: &str,
        membership: bool,
    ) -> bool {
        self.state
            .language
            .schema(&address.type_name)
            .is_some_and(|schema| {
                let private = schema.sensitive(field);
                let reveal =
                    private && self.holds(&Right::Sensitive(address.clone(), field.into()));
                if membership {
                    access.membership(private, reveal)
                } else {
                    access.field(private, reveal)
                }
            })
    }

    /// Compute the declared rate ending at the current report. Recheck
    /// the reader's grants and the identity of the last observation.
    /// An older, unrelated or private window cannot supply a live answer.
    pub fn rate(
        &self,
        address: &Address,
        name: &str,
        samples: &[Option<crate::CounterSample>],
        maximum_gap: std::time::Duration,
    ) -> Option<u64> {
        let schema = self.state.language.schema(&address.type_name)?;
        let source = schema.rate_source(name)?;
        let last = samples.last()?.as_ref()?;
        let current = self.sample(address, source, last.time)?;
        if !std::sync::Arc::ptr_eq(&last.engine, &current.engine)
            || last.event != current.event
            || last.field != current.field
            || last.source != current.source
        {
            return None;
        }
        crate::CounterSample::per_second(samples, maximum_gap)
    }

    // Samples and statements share this boundary. Never use this helper
    // for collections of links. Those need per-edge filtering in project.
    pub(super) fn scalar(&self, address: &Address, field: &str) -> Option<&Value> {
        // 1. The reader needs the live report and its schema. A saved reading from
        // an earlier writer cannot supply evidence for this one.
        if !self.reads(address)
            || !self.state.current(address)
            || self.state.records.recovered(address)
        {
            return None;
        }
        let schema = self.state.language.schema(&address.type_name)?;
        let description = schema.address();
        if !self.reads(&description)
            || !self.field_allowed(self.disclosure(address), address, field, false)
        {
            return None;
        }
        // 2. Check just the requested field and its facet. Requiring the units of
        // unrelated fields could suppress a perfectly readable counter.
        for key in schema.bindings_for(|name| name == field).values() {
            if !self.holds(&Right::Link(description.clone(), key.address()))
                || !self.understands(key)
            {
                return None;
            }
        }
        match self.state.records.get(address)?.fields.get(field)? {
            value @ (Value::Count(_) | Value::Text(_) | Value::Flag(_)) => Some(value),
            _ => None,
        }
    }

    /// Read a declared counter using the caller's monotonic observation time.
    /// The value, its schema and its interpretation must all be readable.
    /// A hidden binding and an unavailable observation both yield `None`.
    pub fn sample(
        &self,
        address: &Address,
        field: &str,
        time: std::time::Duration,
    ) -> Option<crate::CounterSample> {
        let schema = self.state.language.schema(&address.type_name)?;
        let unit = schema.counter_unit(field)?;
        let Value::Count(value) = self.scalar(address, field)? else {
            return None;
        };
        // 3. Keep the private evidence that connects this sample to its
        // predecessor. The public value reveals no journal offset or writer name.
        let revision = self.state.revisions.get(address)?;
        Some(crate::CounterSample {
            engine: self.state.instance.clone(),
            event: revision.event,
            previous: revision.previous,
            source: address.clone(),
            field: field.into(),
            unit: unit.clone(),
            value: *value,
            time,
        })
    }

    /// Filter every record and link using all credentials in this request.
    pub fn view(&self) -> View {
        let mut shown = BTreeMap::new();
        for (address, original) in self.state.records.iter() {
            if self.visible(address) {
                shown.insert(address.clone(), self.project(original));
            }
        }
        View(shown)
    }

    fn visible(&self, address: &Address) -> bool {
        self.state.current(address) && self.holds(&Right::See(address.clone()))
    }

    // The field's own policy still applies. This check is shared by
    // reference fields, membership and the cause of an answer.
    pub(super) fn reveals_link(&self, access: Disclosure, from: &Address, to: &Address) -> bool {
        access.link(
            self.visible(to),
            self.holds(&Right::Link(from.clone(), to.clone())),
        )
    }

    // The caller admits the source, either as a live record or as an
    // authorized historical value. In both cases use today's field grants
    // and require a currently visible target for every disclosed link.
    pub(super) fn project(&self, original: &Record) -> Reading {
        let address = &original.address;
        let access = self.disclosure(address);
        let mut projected = Record::new(address.clone());
        for (name, value) in &original.fields {
            if !self.field_allowed(access, address, name, matches!(value, Value::Members(_))) {
                continue;
            }
            match value {
                // Membership lets the reader navigate a system. A labeled
                // reference also describes a field, so disclosing it requires
                // inspection of the source as well as the edge grant.
                Value::Members(keys) => {
                    let allowed = keys
                        .iter()
                        .filter(|to| self.reveals_link(access, address, to))
                        .cloned()
                        .collect();
                    projected
                        .fields
                        .insert(name.clone(), Value::Members(allowed));
                }
                Value::References(refs) => {
                    let permitted = refs
                        .iter()
                        .filter(|(_, to)| self.reveals_link(access, address, to))
                        .map(|(name, to)| (name.clone(), to.clone()))
                        .collect();
                    projected
                        .fields
                        .insert(name.clone(), Value::References(permitted));
                }
                _ => {
                    projected.fields.insert(name.clone(), value.clone());
                }
            }
        }
        Reading(projected)
    }
}
