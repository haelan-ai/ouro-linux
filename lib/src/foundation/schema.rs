// SPDX-License-Identifier: MPL-2.0

//! A shape checks the representation. A meaning explains what that value
//! describes. A comparison determines whether a difference signals change.
//!
//! Follow a field from its builder through Schema::contract, then look at
//! description_record. A schema first serves an author making a proposal, then a
//! reader inspecting exactly what was accepted.
use super::contract::Meaning as Role;
use super::{
    Address, Behavior, Catalog, Comparison, Counter, Key, Record, Shape, Value, identifier, record,
    standard,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq)]
struct Field {
    name: String,
    shape: Shape,
    meaning: Option<Meaning>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Meaning {
    role: Role,
    counter: Option<Counter>,
    comparison: Comparison,
}

impl Field {
    fn statement(&self) -> bool {
        matches!(
            self.meaning.as_ref().map(|m| &m.role),
            Some(Role::Statement(_))
        )
    }

    fn counter(&self) -> Option<&Counter> {
        self.meaning.as_ref()?.counter.as_ref()
    }

    fn accepts(&self, value: Option<&Value>) -> bool {
        if self.statement() && matches!(value, Some(Value::Text(text)) if text.trim().is_empty()) {
            return false;
        }
        match self.counter() {
            Some(counter) => match value {
                Some(Value::Count(n)) => counter.accepts(Some(*n)),
                None => counter.accepts(None),
                _ => false,
            },
            None => value.is_some_and(|v| v.shape() == self.shape),
        }
    }
}

impl Comparison {
    /// The static term describing this comparison.
    pub const fn definition(self) -> super::declaration::Definition {
        match self {
            Self::Change => standard::terms::CHANGE,
            Self::Sample => standard::terms::SAMPLE,
        }
    }

    /// Resolve the comparison that a field declares or its nature supplies.
    /// Explicit comparisons always win, even on a numeric measurement.
    pub fn resolve(value: &str, comparison: Option<&str>) -> Option<Self> {
        let choices = [Self::Change, Self::Sample];
        let default = choices
            .into_iter()
            .find(|c| matches!(c.definition().uses, [root] if root.name == value))
            .or_else(|| {
                standard::terms::STATEMENTS
                    .iter()
                    .any(|term| term.key.name == value)
                    .then_some(Self::Change)
            })?;
        match comparison {
            None => Some(default),
            Some(name) => choices
                .into_iter()
                .find(|c| c.definition().key.name == name),
        }
    }

    /// The standard definition of this comparison.
    pub fn key(self) -> Key {
        self.definition().key.into()
    }

    /// True only when this comparison treats a difference as a change.
    pub fn signals(self, before: &Value, after: &Value) -> bool {
        self == Self::Change && before != after
    }
}

/// A candidate for admission. A field is required unless explicitly optional. A schema
/// publishes its exact bindings so readers can inspect the same contract.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Schema {
    /// Namespace, kind, version and facet.
    pub type_name: String,
    /// A human-readable explanation of the record's purpose.
    pub description: String,
    managed: bool,
    exclusive: bool,
    persistent: bool,
    versioned: bool,
    fresh_ticks: Option<u64>,
    result: Option<String>,
    reserved: bool,
    facet: Key,
    behavior: Option<Behavior>,
    fields: Vec<Field>,
}

impl Schema {
    /// Select a standard facet by its declared name. Admission checks the
    /// versioned definition and its contract against the active catalog.
    pub fn new(type_name: &str, description: &str) -> Self {
        // The suffix proposes a standard meaning for convenience. Validation still
        // looks up the exact edition in this Engine's catalog. A name can never
        // stand in for a grant.
        let name = type_name.rsplit('.').next().unwrap_or_default();
        let binding = standard::facet(name);
        Self {
            type_name: type_name.into(),
            description: description.into(),
            managed: false,
            exclusive: false,
            persistent: false,
            versioned: false,
            fresh_ticks: None,
            result: None,
            reserved: false,
            facet: binding.map_or_else(|| standard::key(name), |(key, _)| key.into()),
            behavior: binding.map(|(_, behavior)| behavior),
            fields: Vec::new(),
        }
    }

    /// Bind a contributed facet explicitly. The suffix must match its name,
    /// and the behavior must agree with the published contract.
    pub fn facet(mut self, key: Key, behavior: Behavior) -> Self {
        self.facet = key;
        self.behavior = Some(behavior);
        self
    }

    /// Reserve this observation for answers. The schema consents to this
    /// use before a request can bind it. Ordinary writes cannot prefill it.
    pub fn for_answers(mut self) -> Self {
        self.reserved = true;
        self.exclusive = true;
        self
    }

    /// Bind one bounded request to an existing result collection. Both
    /// records use the same ID. Admission verifies both declarations.
    pub fn request(mut self, result: &str, ticks: u64) -> Self {
        self.result = Some(result.into());
        self.fresh_ticks = Some(ticks);
        self
    }

    /// Which collection reports the outcome, if the request is executable?
    pub fn result(&self) -> Option<&str> {
        self.result.as_deref()
    }

    /// Whether an observation must accompany an admitted request.
    pub fn reserved(&self) -> bool {
        self.reserved
    }

    /// Require creation at a vacant address and a matching version for
    /// every replacement. Use this for edits based on a prior reading.
    pub fn versioned(mut self) -> Self {
        self.versioned = true;
        self
    }

    /// Whether an unconditional report would bypass a required version check.
    pub fn requires_version(&self) -> bool {
        self.versioned
    }

    /// Keep a report current for this many ticks after acceptance. The
    /// steward supplies the clock. Zero would expire a report as it arrives.
    pub fn fresh_for(mut self, ticks: u64) -> Option<Self> {
        self.fresh_ticks = Some(ticks);
        (ticks > 0).then_some(self)
    }

    /// The declared lifetime of a fresh report. Absent means no time limit.
    pub fn fresh_ticks(&self) -> Option<u64> {
        self.fresh_ticks
    }

    /// Require a single active writer for the entire collection. Each
    /// address still requires an independent operation grant.
    pub fn exclusive(mut self) -> Self {
        self.exclusive = true;
        self
    }

    /// Keep these observations across restarts. Only an exclusive writer
    /// can adopt them in a new Engine. Reports with freshness deadlines
    /// need a fresh observation instead of a new lease on an old value.
    pub fn persistent(mut self) -> Self {
        self.persistent = true;
        self
    }

    /// Whether the writer has explicitly asked to keep these observations.
    pub fn persists(&self) -> bool {
        self.persistent
    }

    /// Whether every write must carry the current claim.
    pub fn requires_claim(&self) -> bool {
        self.exclusive
    }

    pub(super) fn managed(mut self) -> Self {
        self.managed = true;
        self
    }

    /// The declared minimum contract. An unknown facet has no default.
    pub fn behavior(&self) -> Option<Behavior> {
        self.behavior
    }

    pub(super) fn writable(&self) -> bool {
        // A secret requires a separate delivery mechanism. The ordinary
        // record store cannot issue a grant to write one into its journal.
        !self.managed && self.behavior != Some(Behavior::Secret)
    }

    /// Declare a field without a semantic assertion.
    pub fn field(mut self, name: &str, shape: Shape) -> Self {
        self.fields.push(Field {
            name: name.into(),
            shape,
            meaning: None,
        });
        self
    }

    /// Declare a fact or a refinement of a fact. Differences signal changes.
    pub fn fact(self, name: &str, shape: Shape, nature: Key) -> Self {
        self.described(name, shape, Role::Fact(nature))
    }

    /// Bind a scalar field to an observation, assertion or hypothesis.
    /// A contributed refinement must lead to the corresponding standard root.
    /// The shape describes the value. Its name has no bearing on its role.
    pub fn statement(self, name: &str, shape: Shape, nature: impl Into<Key>) -> Self {
        self.described(name, shape, Role::Statement(nature.into()))
    }

    fn described(mut self, name: &str, shape: Shape, role: Role) -> Self {
        self.fields.push(Field {
            name: name.into(),
            shape,
            meaning: Some(Meaning {
                role,
                counter: None,
                comparison: Comparison::Change,
            }),
        });
        self
    }

    /// Declare an instantaneous nonnegative measurement in a named unit.
    pub fn measurement(self, name: &str, nature: Key, unit: Key) -> Self {
        self.measured(name, nature, unit, None)
    }

    /// Declare a cumulative count. Only a unit of the standard event
    /// quantity supports the rate calculation.
    pub fn counter(self, name: &str, unit: Key) -> Self {
        self.counter_with(name, unit, Counter::default())
    }

    /// Declare restrictions and a derivation on the source itself. The
    /// derived name is reserved, so writers cannot submit a computed value.
    pub fn counter_with(self, name: &str, unit: Key, policy: Counter) -> Self {
        self.measured(name, standard::measurement(), unit, Some(policy))
    }

    /// A measurement with an explicit refinement and an optional counter
    /// policy. Both the nature and unit must resolve before admission.
    pub fn measured(
        mut self,
        name: &str,
        nature: Key,
        unit: Key,
        counter: Option<Counter>,
    ) -> Self {
        self.fields.push(Field {
            name: name.into(),
            shape: Shape::Count,
            meaning: Some(Meaning {
                role: Role::Measurement {
                    nature,
                    unit: Some(unit),
                    counter: counter.is_some(),
                },
                counter,
                comparison: Comparison::Sample,
            }),
        });
        self
    }

    /// Override the comparison of one declared fact, statement or measurement.
    /// Unknown fields cannot silently acquire a default.
    pub fn comparing(mut self, name: &str, comparison: Comparison) -> Option<Self> {
        self.fields
            .iter_mut()
            .find(|field| field.name == name)?
            .meaning
            .as_mut()?
            .comparison = comparison;
        Some(self)
    }

    /// Return the comparison for a field that has a declared meaning.
    pub fn comparison(&self, name: &str) -> Option<Comparison> {
        Some(self.meaning(name)?.comparison)
    }

    fn meaning(&self, name: &str) -> Option<&Meaning> {
        self.fields
            .iter()
            .find(|f| f.name == name)?
            .meaning
            .as_ref()
    }

    pub(crate) fn counter_unit(&self, name: &str) -> Option<&Key> {
        let meaning = self.meaning(name)?;
        meaning.counter.as_ref()?;
        meaning.role.unit()
    }

    /// Use the admitted meaning. A state facet on its own tells us
    /// nothing about how a writer arrived at the value in this field.
    pub(crate) fn role(&self, name: &str) -> Option<&Role> {
        Some(&self.meaning(name)?.role)
    }

    pub(crate) fn sensitive(&self, name: &str) -> bool {
        self.meaning(name)
            .and_then(|m| m.counter.as_ref())
            .is_some_and(|c| c.sensitive)
    }

    /// Look up a declared derivation. A matching suffix alone carries no meaning.
    pub fn rate_source(&self, rate: &str) -> Option<&str> {
        self.fields.iter().find_map(|field| {
            let counter = field.counter()?;
            (counter.rate.as_deref() == Some(rate)).then_some(field.name.as_str())
        })
    }

    /// The address of this schema's description.
    pub fn address(&self) -> Address {
        Address::new(standard::SCHEMA, &self.type_name)
    }

    pub(crate) fn bindings(&self) -> BTreeMap<String, Key> {
        self.bindings_for(|_| true)
    }

    pub(crate) fn bindings_for(&self, include: impl Fn(&str) -> bool) -> BTreeMap<String, Key> {
        // The full schema and the counter reader use the same binding logic. The
        // reader can select one field without needing permission to inspect every
        // other relationship in the record.
        let mut refs = BTreeMap::from([("facet".into(), self.facet.clone())]);
        for field in self.fields.iter().filter(|f| include(&f.name)) {
            let Some(m) = &field.meaning else {
                continue;
            };
            let name = &field.name;
            refs.insert(
                format!("{name}.nature"),
                m.role.nature().expect("declared meaning").clone(),
            );
            refs.insert(format!("{name}.comparison"), m.comparison.key());
            if let Some(unit) = m.role.unit() {
                refs.insert(format!("{name}.unit"), unit.clone());
            }
            if m.counter.is_some() {
                refs.insert(format!("{name}.counter"), standard::count());
            }
        }
        refs
    }

    /// Render the record published at admission. Each relationship is
    /// filtered independently when a caller reads its description.
    pub fn description_record(&self) -> Record {
        let fields = self
            .fields
            .iter()
            .map(|f| (f.name.clone(), f.shape))
            .collect();
        let counters = self
            .fields
            .iter()
            .filter_map(|field| {
                let counter = field.counter()?;
                Some((field.name.clone(), counter.clone()))
            })
            .collect();
        let mut references: BTreeMap<_, _> = self
            .bindings()
            .into_iter()
            .map(|(name, k)| (name, k.address()))
            .collect();
        if let Some(output) = self.result() {
            references.insert("result".into(), Address::new(standard::SCHEMA, output));
        }
        Record::new(self.address())
            .with("reserved", Value::Flag(self.reserved))
            .with("description", Value::Text(self.description.clone()))
            .with("managed", Value::Flag(self.managed))
            .with("exclusive", Value::Flag(self.exclusive))
            .with("persistent", Value::Flag(self.persistent))
            .with("versioned", Value::Flag(self.versioned))
            // No positive lifetime can collide with the unbounded encoding.
            .with("fresh_ticks", Value::Count(self.fresh_ticks.unwrap_or(0)))
            .with("fields", Value::Layout(fields))
            .with("counters", Value::Counters(counters))
            .with(
                "behavior",
                Value::Text(self.behavior.map_or("", Behavior::name).into()),
            )
            .with("references", Value::References(references))
    }

    /// The same typed description that an external declaration must satisfy.
    /// The original shape, lifetime and counter limits remain on this schema.
    pub fn contract(&self) -> Option<Record<super::contract::Contract>> {
        use super::contract::{Binding, Contract};
        let fields = self
            .fields
            .iter()
            .map(|f| {
                let meaning = match &f.meaning {
                    None => Role::Unspecified,
                    Some(m) => m.role.clone(),
                };
                Binding {
                    name: f.name.clone(),
                    meaning,
                    comparison: f.meaning.as_ref().map(|m| m.comparison),
                }
            })
            .collect();
        Some(
            Contract {
                description: self.description.clone(),
                behavior: self.behavior?,
                facet: Some(self.facet.clone()),
                fields,
            }
            .describe(&self.type_name),
        )
    }

    pub(super) fn valid(&self, catalog: &Catalog) -> bool {
        // Validate the declaration before it can describe any records. An
        // exclusive collection needs a writable schema. Duplicate names would hide
        // a previous field when projected into a map.
        let Some(contract) = self.contract() else {
            return false;
        };
        let mut names = BTreeSet::new();
        (!self.reserved
            || self.behavior == Some(Behavior::Observation)
                && self.exclusive
                && !self.versioned
                && !self.persistent
                && self.fresh_ticks.is_none())
            && (self.result.is_none()
                || self.behavior == Some(Behavior::Request)
                    && !self.exclusive
                    && !self.versioned
                    && self.fresh_ticks.is_some_and(|ticks| ticks > 0))
            && (!(self.exclusive || self.versioned || self.fresh_ticks.is_some())
                || self.writable())
            && (!self.persistent
                || (self.exclusive
                    && self.fresh_ticks.is_none()
                    && self.behavior == Some(Behavior::Observation)))
            && record::valid_type(&self.type_name)
            && catalog.resolve(contract, |_| true).is_ok()
            && !self.fields.is_empty()
            && self.fields.iter().all(|f| {
                identifier(&f.name)
                    && names.insert(&f.name)
                    && (!f.statement()
                        || matches!(f.shape, Shape::Text | Shape::Flag | Shape::Count))
                    && f.counter().is_none_or(|counter| {
                        counter.min <= counter.max
                            && counter
                                .rate
                                .as_ref()
                                .is_none_or(|rate| identifier(rate) && names.insert(rate))
                    })
            })
    }

    pub(super) fn accepts(&self, record: &Record) -> bool {
        if self.type_name != record.address.type_name || !record.address.valid() {
            return false;
        }
        // Field names are unique in an admitted schema. Count the ones
        // actually supplied. An extra key (even a derived name) cannot
        // pass as a missing optional count.
        let mut present = 0;
        for field in &self.fields {
            let value = record.fields.get(&field.name);
            if !field.accepts(value) {
                return false;
            }
            present += usize::from(value.is_some());
        }
        present == record.fields.len() && record.links().all(Address::valid)
    }
}
