// SPDX-License-Identifier: MPL-2.0

//! What a reader is served about what the store holds: each claimed type's
//! schema, each namespace and the conditions declared in it. Nothing
//! reaches a reader as one but through here, and all of it was made with
//! a description: a writer's schema only through [`Schema::checked`] and
//! [`Schema::intent`], which refuse one that leaves its type or a field
//! undescribed, and the store's own additions, `source` and its two
//! conditions, only through constructors that fail the build without one
//! ([`Own::new`], [`described::source_field`]). Its maps are its own: the
//! rest of the store reads them, and never writes a `.schema` record of
//! theirs ([`Published::owns`]).

use std::collections::BTreeMap;

use crate::{
    Collection, Error, Event, Key, Result, described,
    lifecycle::{Cause, Inventory},
};

/// A condition the store sets itself, in any namespace: its name and what
/// it says. A `const` that leaves the description out fails the build.
pub struct Own {
    pub name: &'static str,
    pub description: &'static str,
}

impl Own {
    pub const fn new(name: &'static str, description: &'static str) -> Self {
        if description.is_empty() {
            panic!("each of the store's own conditions says what it is");
        }
        Self { name, description }
    }
}

/// The store's own conditions, declared once, store-wide: every namespace's
/// published schema lists them, and any namespace may hold them.
pub const OWN: [Own; 2] = [
    Own::new(
        crate::DESCRIBED,
        "whether every part that wrote in this namespace described what it wrote: unmet, its reason is the store's refusal",
    ),
    Own::new(
        crate::SATISFIED,
        "whether every type this namespace's programs want has a producer on this node, nothing is produced twice and no waits loop",
    ),
];

/// Recovery of a snapshot is one judgment for the entire node. Listing
/// it under every writer would suggest each writer could attest to it.
const RESTORATION: Own = Own::new(
    crate::RESTORED,
    "whether the store finished checking the saved collections for this boot with no refusal or writer still outstanding",
);

fn reserved(namespace: &str) -> impl Iterator<Item = &'static Own> {
    OWN.iter()
        .chain((namespace == "node").then_some(&RESTORATION))
}

/// A claimed type's schema as the store publishes it: its class lines and
/// what its writer gave, checked, rendered from the checked form.
#[derive(Clone)]
pub struct Schema {
    /// The claim operation determines the class. The proposed name
    /// cannot choose which permissions or delivery path apply.
    kind: described::Kind,
    /// Its class and what follows from it, such as `class: state` and
    /// `mark: no`, each a line.
    header: String,
    /// The writer's schema, as parsed and checked, with `source` for a
    /// state or secret type.
    published: yaml::Value,
    /// For a state or secret type, the shape its records are held to (none
    /// for one described with no fields); for an intent, nothing.
    shape: Option<Option<yaml::Value>>,
    /// Lines the store adds after it, such as `persist: yes`.
    after: Vec<String>,
}

impl Schema {
    pub(super) fn kind(&self) -> described::Kind {
        self.kind
    }

    pub(super) fn description(&self) -> &str {
        self.published
            .get("description")
            .and_then(yaml::Value::as_str)
            .unwrap_or_default()
    }

    pub(super) fn library(&self) -> bool {
        self.published.get("library").is_some()
    }

    // Configuration is checked by its owner, so it has no observation
    // shape. Its published fields can still declare relationships.
    pub(super) fn navigation_shape(&self) -> yaml::Value {
        match &self.shape {
            // An observation without a declared shape still carries the
            // store's standard source. An intent declares its own fields.
            Some(None) => yaml::Value::Map(vec![(
                "fields".to_owned(),
                yaml::Value::List(vec![described::source_field()]),
            )]),
            _ => self.published.clone(),
        }
    }

    pub(super) fn fields(&self) -> &[yaml::Value] {
        match self.published.get("fields") {
            Some(yaml::Value::List(fields)) => fields,
            _ => &[],
        }
    }

    pub(super) fn describes_library(&self) -> bool {
        let named = |name: &str| {
            self.fields()
                .iter()
                .find(|field| field.get("name").and_then(yaml::Value::as_str) == Some(name))
        };
        fn shape(field: &yaml::Value) -> Option<&str> {
            field.get("type").and_then(yaml::Value::as_str)
        }
        ["category", "description", "behavior"]
            .iter()
            .all(|name| named(name).and_then(shape) == Some("text"))
            && named("uses").is_some_and(|links| {
                shape(links) == Some("list")
                    && links.get("items").and_then(shape) == Some("text")
                    && links.get(crate::links::MARK).and_then(yaml::Value::as_str) == Some("record")
            })
    }

    /// A state or secret type's, `text` its writer's schema for every one
    /// of `collections`: refused unless it describes the type and every
    /// field; `source`, the store's own field, is added where it isn't
    /// there.
    pub fn checked(collections: &[Collection], header: &str, text: &str) -> Result<Self> {
        let kind = if header.starts_with("class: secret\n") {
            described::Kind::Secret
        } else {
            described::Kind::State
        };
        described::check(text, kind).map_err(|why| refusal(collections, &why))?;
        let shape = described::shape(text);
        // A type described with no fields holds records to no shape: what
        // was checked is published, and no fields list is made up for it.
        let published = match &shape {
            Some(shape) => shape.clone(),
            None => parsed(collections, text)?,
        };
        Ok(Self {
            kind,
            header: header.to_owned(),
            published,
            shape: Some(shape),
            after: Vec::new(),
        })
    }

    /// An intent's, with or without a lifetime, `text` its writer's schema:
    /// refused unless it describes the type and every field, as a state
    /// type's.
    pub fn intent(collections: &[Collection], header: &str, text: &str) -> Result<Self> {
        let kind = if header.lines().any(|line| line.starts_with("lifetime: ")) {
            described::Kind::Ask
        } else {
            described::Kind::Config
        };
        described::check(text, kind).map_err(|why| refusal(collections, &why))?;
        Ok(Self {
            kind,
            header: header.to_owned(),
            published: parsed(collections, text)?,
            shape: None,
            after: Vec::new(),
        })
    }

    pub(crate) fn input(&self) -> bool {
        self.header.starts_with("class: state\n")
            && self.published.get("reference").is_none()
            && !self.header.lines().any(|line| line == "reference: no")
    }

    pub(crate) fn bind(
        &mut self,
        protocol: Option<crate::configuration::Role>,
        prerequisite: bool,
    ) {
        if protocol.is_some_and(|role| role != crate::configuration::Role::RuleState)
            && self.published.get("reference").is_none()
        {
            self.header.push_str("reference: no\n");
        }
        if prerequisite {
            self.header.push_str("prerequisite: yes\n");
        }
    }

    pub(crate) fn observed_by(&self) -> Option<&str> {
        self.published
            .get("observed-by")
            .and_then(yaml::Value::as_str)
    }

    pub(crate) fn result(&self) -> Option<&str> {
        self.published.get("result").and_then(yaml::Value::as_str)
    }

    /// Whether it says `chat: yes`: a person can talk through its kind.
    pub(crate) fn chats(&self) -> bool {
        self.published.get("chat").and_then(yaml::Value::as_str) == Some("yes")
    }

    /// Whether `name` is one of its top-level fields.
    pub(crate) fn holds(&self, name: &str) -> bool {
        matches!(self.published.get("fields"), Some(yaml::Value::List(fields))
            if fields.iter().any(|field| field.get("name").and_then(yaml::Value::as_str) == Some(name)))
    }

    /// Compare the declaration as it will be published after the separate
    /// persistence claim. Only the store can supply the persistence mark.
    pub(super) fn persisted_text(&self) -> String {
        let mut text = self.text();
        if !self.after.iter().any(|line| line == "persist: yes") {
            text.push_str("persist: yes\n");
        }
        text
    }

    /// What it's published as.
    fn text(&self) -> String {
        let mut text = format!("{}{}", self.header, yaml::render(&self.published));
        for line in &self.after {
            text.push_str(line);
            text.push('\n');
        }
        text
    }
}

/// `text`, a writer's schema, as a map.
fn parsed(collections: &[Collection], text: &str) -> Result<yaml::Value> {
    match yaml::parse(text) {
        Ok(mut documents) => match documents.pop() {
            Some((_, map @ yaml::Value::Map(_))) => Ok(map),
            _ => Err(refusal(collections, "it isn't a map of its keys")),
        },
        Err(why) => Err(refusal(collections, &why.to_string())),
    }
}

/// The refusal of a schema of `collections` that doesn't describe them.
fn refusal(collections: &[Collection], why: &str) -> Error {
    let names: Vec<String> = collections.iter().map(ToString::to_string).collect();
    Error::Denied(format!(
        "{}: its schema doesn't describe it: {why}",
        names.join(", ")
    ))
}

/// What the store serves of its types, namespaces and conditions.
#[derive(Clone, Default)]
pub struct Published {
    /// Each claimed type's schema, and the record it's served as.
    schemas: BTreeMap<Collection, (Schema, Key)>,
    /// Each state or secret type's shape, as its checked schema gives it:
    /// a record names no other field.
    shapes: BTreeMap<Collection, Option<yaml::Value>>,
    /// Each namespace as its writers described it: what it is, and each
    /// condition they declared in it, by name, with what it says.
    namespaces: BTreeMap<String, (String, BTreeMap<String, String>)>,
}

impl Published {
    /// Publishes `schema` for `collection`, as `<type>.schema` in
    /// `records`, and keeps its shape for a state or secret type. A claim
    /// again whose schema differs replaces the older record, and the same
    /// text again changes nothing: the latest claim's checked schema is
    /// what's served. The event to send, if any.
    pub fn claim(
        &mut self,
        records: &mut Inventory,
        admitted: super::admission::Admitted,
    ) -> Option<Event> {
        let (ref collection, mut schema) = admitted.into_parts();
        if let Some(shape) = &schema.shape {
            self.shapes.insert(collection.clone(), shape.clone());
        }
        if collection.r#type.ends_with(".schema") || collection.r#type.is_empty() {
            return None;
        }
        let key = Key::new(
            collection.namespace(),
            &format!("{}.schema", collection.r#type),
            "default",
        );
        // A new description from the same owner does not revoke the
        // store's declarations about this type. A release removes them.
        if let Some((previous, _)) = self.schemas.get(collection)
            && schema.header.starts_with("class: state\n")
            && previous.header.starts_with("class: state\n")
        {
            schema.after.clone_from(&previous.after);
        }
        let text = schema.text().into_bytes();
        let event = records
            .put(&key, text, Cause::Publication)
            .expect("the store exclusively publishes schema records");
        self.schemas.insert(collection.clone(), (schema, key));
        event
    }

    /// Adds `line` after `collection`'s published schema, once.
    pub fn add(
        &mut self,
        records: &mut Inventory,
        collection: &Collection,
        line: &str,
    ) -> Option<Event> {
        let (schema, key) = self.schemas.get_mut(collection)?;
        if schema.after.iter().any(|said| said == line) {
            return None;
        }
        schema.after.push(line.to_owned());
        records.get(key)?;
        records
            .put(key, schema.text().into_bytes(), Cause::Publication)
            .expect("the store exclusively publishes schema records")
    }

    /// After a refusal this boot's rows cannot replace the saved ones.
    /// Withdraw just the store's persistence mark, leaving the writer's
    /// description and the protections on live records in place.
    pub(super) fn suspend_checkpoint(
        &mut self,
        records: &mut Inventory,
        collection: &Collection,
    ) -> Option<Event> {
        let (schema, key) = self.schemas.get_mut(collection)?;
        let index = schema
            .after
            .iter()
            .position(|line| line == "persist: yes")?;
        schema.after.remove(index);
        records.get(key)?;
        records
            .put(key, schema.text().into_bytes(), Cause::Publication)
            .expect("the store exclusively publishes schema records")
    }

    /// Takes `collection`'s published schema away, as its writer goes and
    /// its records with it.
    pub fn release(&mut self, records: &mut Inventory, collection: &Collection) -> Option<Event> {
        self.shapes.remove(collection);
        let (_, key) = self.schemas.remove(collection)?;
        records
            .retire(&key, Cause::Publication)
            .expect("published schema")
    }

    /// `collection`'s published schema, if it's claimed.
    pub(crate) fn schema(&self, collection: &Collection) -> Option<&Schema> {
        self.schemas.get(collection).map(|(schema, _)| schema)
    }

    /// `collection`'s shape, if it's a state or secret type the store
    /// knows: none inside for one described with no fields.
    pub fn shape(&self, collection: &Collection) -> Option<&Option<yaml::Value>> {
        self.shapes.get(collection)
    }

    /// Whether `key` is a record this publishes, which nothing else in the
    /// store may write: every `.schema` record is the store's alone.
    pub fn owns(&self, key: &Key) -> bool {
        key.r#type.ends_with(".schema")
    }

    /// Whether `name` is a condition `namespace` may hold: one its writers
    /// declared there, or one of the store's own.
    pub fn declares(&self, namespace: &str, name: &str) -> bool {
        own(namespace, name)
            || self
                .namespaces
                .get(namespace)
                .is_some_and(|(_, declared)| declared.contains_key(name))
    }

    /// Says what `namespace` is, `description`, and each of `conditions`,
    /// as [`Store::describe`](crate::Store::describe) asks, publishing it as
    /// `<namespace>.schema` in `records`. The event to send, if it
    /// changed.
    pub fn describe(
        &mut self,
        records: &mut Inventory,
        namespace: &str,
        description: &str,
        conditions: &[(String, String)],
    ) -> Result<Option<Event>> {
        if description.trim().is_empty() || conditions.iter().any(|(_, d)| d.trim().is_empty()) {
            return Err(Error::Denied(format!(
                "{namespace}: a namespace and each of its conditions say what they are"
            )));
        }
        if let Some((name, _)) = conditions.iter().find(|(name, _)| own(namespace, name)) {
            return Err(Error::Denied(format!(
                "{namespace}/{name} is the store's own condition: no one else declares it"
            )));
        }
        let (held, declared) = self
            .namespaces
            .entry(namespace.to_owned())
            .or_insert_with(|| (description.to_owned(), BTreeMap::new()))
            .clone();
        if held != description {
            return Err(Error::Denied(format!(
                "{namespace} is described already, otherwise: {held}"
            )));
        }
        for (name, said) in conditions {
            if let Some(other) = declared.get(name)
                && other != said
            {
                return Err(Error::Denied(format!(
                    "{namespace}/{name} is declared already, otherwise: {other}"
                )));
            }
        }
        let entry = self.namespaces.get_mut(namespace).expect("held above");
        for (name, said) in conditions {
            entry.1.insert(name.clone(), said.clone());
        }
        let text = namespace_schema(namespace, &entry.0, &entry.1);
        let key = Key::new(namespace, &format!("{namespace}.schema"), "default");
        records.put(&key, text.into_bytes(), Cause::Publication)
    }
}

/// Whether `name` is one of the store's own conditions.
pub fn own(namespace: &str, name: &str) -> bool {
    reserved(namespace).any(|own| own.name == name)
}

/// A namespace's schema, as the store publishes it: its class, then what
/// it is and each condition declared in it with what it says, beside the
/// store's own, which any namespace may hold, rendered as the type
/// schemas are.
fn namespace_schema(
    namespace: &str,
    description: &str,
    conditions: &BTreeMap<String, String>,
) -> String {
    let scalar = |text: &str| yaml::Value::Scalar(text.to_owned());
    let mut all: Vec<(&str, &str)> = conditions
        .iter()
        .map(|(name, said)| (name.as_str(), said.as_str()))
        .chain(reserved(namespace).map(|own| (own.name, own.description)))
        .collect();
    all.sort();
    let listed = all
        .into_iter()
        .map(|(name, said)| {
            yaml::Value::Map(vec![
                ("name".to_owned(), scalar(name)),
                ("description".to_owned(), scalar(said)),
            ])
        })
        .collect();
    let value = yaml::Value::Map(vec![
        ("description".to_owned(), scalar(description)),
        ("conditions".to_owned(), yaml::Value::List(listed)),
    ]);
    format!("class: namespace\n{}", yaml::render(&value))
}
