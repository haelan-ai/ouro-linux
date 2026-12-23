// SPDX-License-Identifier: MPL-2.0

//! The Foundation describes the Ring. The Ring governs the Foundation.
//!
//! A schema is data, including the schema of a schema. The interpreter
//! supplies the initial shapes and the first trusted description.
//!
//! A definition gives one term a meaning. A schema uses terms to describe a type
//! of record. The catalog holds the definitions that have passed the Ring.
//! Together with the admitted schemas, it forms this Engine's language.
//!
//! Start at standard::library for the words themselves. Follow publish below to
//! see how a proposal becomes usable by later schemas.
pub mod contract;
pub mod counter;
pub mod declaration;
mod definitions;
pub mod evidence;
pub mod investigation;
mod rate;
pub mod record;
mod schema;
mod vocabulary;
pub use vocabulary::Vocabulary;
pub mod standard;

pub use counter::Counter;
use definitions::Catalog;
pub use definitions::{Behavior, Category, Comparison, Definition, Key};
pub use evidence::{Assessment, Bearing, Evidence, Form, Statement};
pub use rate::CounterSample;
pub(crate) use record::identifier;
pub use record::{Address, Record, Shape, Value};
pub use schema::Schema;
use std::collections::{BTreeMap, BTreeSet};

/// The active language of one engine. Only the Ring may admit additions.
///
/// ```compile_fail
/// use ouro::Foundation;
/// let unchecked = Foundation::default();
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Foundation {
    schemas: BTreeMap<String, Schema>,
    catalog: Catalog,
}

/// The validated language and its published records advance together.
/// Dropping a failed candidate leaves both parts unchanged.
pub(crate) struct Publication {
    pub(crate) language: Foundation,
    pub(crate) records: Vec<Record>,
}

impl Foundation {
    // An empty language is useful only while building a candidate engine. It has
    // no public constructor and cannot accept ordinary data.
    pub(crate) fn empty() -> Self {
        Self {
            schemas: BTreeMap::new(),
            catalog: Catalog::default(),
        }
    }

    pub(crate) fn visible(
        &self,
        key: &Key,
        reads: impl Fn(&Key) -> bool,
        links: impl Fn(&Key, &Key) -> bool,
    ) -> bool {
        self.catalog.accessible(key, reads, links)
    }

    pub(crate) fn schema(&self, name: &str) -> Option<&Schema> {
        self.schemas.get(name)
    }

    // A unit can have the same name in two releases and mean something
    // different. Bind the entire reachable vocabulary, in key order.
    pub(crate) fn meanings(&self, schema: &Schema) -> Vec<Record> {
        let mut pending: Vec<_> = schema.bindings().into_values().collect();
        let mut terms = BTreeMap::new();
        while let Some(key) = pending.pop() {
            if terms.contains_key(&key) {
                continue;
            }
            let definition = self.catalog.get(&key).expect("admitted schema binding");
            pending.extend(definition.uses.iter().cloned());
            terms.insert(key, definition.record());
        }
        terms.into_values().collect()
    }

    pub(crate) fn accepts(&self, record: &Record) -> bool {
        self.schema(&record.address.type_name)
            .is_some_and(|s| s.accepts(record))
    }

    pub(crate) fn writable(&self, address: &Address) -> bool {
        self.schema(&address.type_name)
            .is_some_and(Schema::writable)
    }

    pub(crate) fn declare(&self, schema: &Schema) -> Option<Publication> {
        // Every publisher's vocabulary has the same interpreter-supplied
        // layout. An ordinary declaration cannot occupy that collection.
        if schema.type_name.ends_with(".Definition.v1.definition") {
            return None;
        }
        let mut next = Publication::new(self);
        next.add_schema(schema.clone())?;
        Some(next)
    }

    pub(crate) fn publish(&self, items: &[Definition]) -> Option<Publication> {
        // The Engine and the stand-alone vocabulary check share this
        // starting condition. No prefix can define its own missing laws.
        if items.is_empty() || (self.schemas.is_empty() && !items.starts_with(&standard::library()))
        {
            return None;
        }
        let mut next = Publication::new(self);
        // 1. Stage every definition in a private copy. References can point to
        // earlier entries, including earlier rows in this batch. One bad row drops
        // the entire candidate.
        let mut namespaces = BTreeSet::new();
        for item in items {
            if !next.language.catalog.insert(item) {
                return None;
            }
            namespaces.insert(&item.key.namespace);
        }
        // A closed initial vocabulary describes the schema of a schema.
        // Check the interpreter's seed against that vocabulary and itself.
        if next.language.schemas.is_empty() {
            next.add_schema(standard::schema())?;
        }
        // 2. The first publication under each namespace needs a record layout for
        // its terms. All publishers use the same template.
        for namespace in namespaces {
            let schema = definitions::declaration(namespace);
            if next.language.schema(&schema.type_name).is_none() {
                next.add_schema(schema)?;
            }
        }
        for item in items {
            // 3. Validate the data readers will see against that layout. The
            // checked language and the visible records travel together to the
            // engine.
            let record = item.record();
            if !next.language.accepts(&record) {
                return None;
            }
            next.records.push(record);
        }
        Some(next)
    }
}

impl Publication {
    fn new(language: &Foundation) -> Self {
        Self {
            language: language.clone(),
            records: Vec::new(),
        }
    }

    fn add_schema(&mut self, schema: Schema) -> Option<()> {
        // An ordinary observation can never be appropriated by defining
        // a request after the fact. Two request types sharing an output
        // would also make the same ID ambiguous.
        if let Some(result) = schema.result()
            && (!self.language.schema(result)?.reserved()
                || self
                    .language
                    .schemas
                    .values()
                    .any(|s| s.result() == Some(result)))
        {
            return None;
        }
        let record = schema.description_record();
        // Normally a previously admitted schema describes this candidate. At the
        // beginning only the exact built-in seed can describe itself. Comparing it
        // with the seed prevents an arbitrary proposal from selecting its own
        // admission rules.
        let layout = match self.language.schema(standard::SCHEMA) {
            Some(active) => active,
            None if schema == standard::schema() => &schema,
            None => return None,
        };
        if self.language.schemas.contains_key(&schema.type_name)
            || !schema.valid(&self.language.catalog)
            || !layout.accepts(&record)
        {
            return None;
        }
        self.records.push(record);
        self.language
            .schemas
            .insert(schema.type_name.clone(), schema);
        Some(())
    }
}
