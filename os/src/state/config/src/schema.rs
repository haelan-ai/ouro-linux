// SPDX-License-Identifier: MPL-2.0

//! Schemas: what a kind's spec may hold. An owner checks each document
//! against its kind's schema, which names every field, its shape, and
//! whether it's required. Errors give the field's path, such as
//! `spec.routes[1].via`, and a field the schema doesn't name is refused,
//! so a typo never silently does nothing.
//!
//! A schema is also published, as YAML from [`render`], so a client such
//! as `ouro` builds and checks documents from the owner's own schema
//! instead of a copy. A schema's root is a map: the kind's spec.

use crate::foundation::{Comparison, Definition, standard};
use crate::yaml::Value;
pub use yaml::shape::*;

/// The text formats config adds to the shapes' own, which a published
/// schema may name: durations, and an observed record's field written
/// plainly.
pub const FORMATS: [&Check; 2] = [&crate::duration::DURATION, &crate::expression::RECORD];

/// What every read the store serves gives in place of a sensitive value,
/// and, in an apply, what keeps the value in force.
pub use store::sensitive::MASK;

/// What a field means. A comparison tells history and baseline readers
/// which changes matter. It never changes the subject's access policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nature {
    Fact,
    Measurement,
    /// A measurement with a unit supplied by a Foundation definition.
    Counter(Definition, Comparison),
    /// An admitted refinement of a fact or measurement, possibly from another library.
    Defined(Definition, Comparison),
    /// A whole-number rate from another counter on the same observation.
    Rate(&'static str, Comparison),
}

// A running count is unsigned. The record format here has a signed
// upper limit, so declare the portion it can represent. The rate uses
// the same integer range. Either field can be absent from a report.
const COUNT: &crate::foundation::counter::Counter =
    &crate::foundation::counter::Counter::bounded(i64::MAX as u64);
const COUNT_SHAPE: Shape = Shape::Integer {
    min: COUNT.min as i64,
    max: COUNT.max as i64,
};

impl Observed {
    pub const fn compared(self, comparison: Comparison) -> Self {
        let nature = match self.nature {
            Nature::Counter(unit, _) => Nature::Counter(unit, comparison),
            Nature::Defined(meaning, _) => Nature::Defined(meaning, comparison),
            Nature::Fact => Nature::Defined(standard::FACT, comparison),
            Nature::Measurement => Nature::Defined(standard::READING, comparison),
            Nature::Rate(source, _) => Nature::Rate(source, comparison),
        };
        Self { nature, ..self }
    }

    /// The source supplies both the unit and its definition.
    pub const fn rate(name: &'static str, source: &'static str, description: &'static str) -> Self {
        Self {
            name,
            shape: COUNT_SHAPE,
            nature: Nature::Rate(source, Comparison::Sample),
            description,
        }
    }

    /// Declare the count once. Its bounds, nature and unit follow.
    pub const fn counter(
        name: &'static str,
        unit: protocol::foundation::Definition,
        description: &'static str,
    ) -> Self {
        assert!(
            matches!(unit.category, protocol::foundation::Category::Unit),
            "a counter needs a unit"
        );
        Self {
            name,
            shape: COUNT_SHAPE,
            nature: Nature::Counter(unit, Comparison::Sample),
            description,
        }
    }
}

/// The fields a state type's published schema (`<type>.state.schema`)
/// marks `value: measurement`: readings that move on their own. A field
/// with no mark, or a type with no schema, has none.
pub fn measurements(schema: &str) -> std::collections::BTreeSet<String> {
    store::described::measurements(schema)
}

/// One field of a type's observed state: its name, shape, nature, and what
/// it says, in a line.
pub struct Observed {
    pub name: &'static str,
    pub shape: Shape,
    pub nature: Nature,
    pub description: &'static str,
}

/// A config kind, described: its type, what it is, and its spec's shape,
/// each field of which says what it's for. The only way to make one is
/// [`Kind::new`], which refuses, at build time in a `const`, a kind that
/// doesn't say what it is, or a field of its spec, at any depth, that
/// doesn't. It publishes as `<type>.schema`, `description:` first.
#[derive(Clone, Copy)]
pub struct Kind {
    r#type: &'static str,
    description: &'static str,
    shape: &'static Shape,
    /// The fields that hold another record's address, each with its
    /// `link` mark, by its path (`Described::linked`).
    links: &'static [(&'static str, &'static str)],
    /// The fields that name the intents a document of the kind lets its
    /// program act on for it, each marked `grants: x`, by its path.
    grants: &'static [&'static str],
    observation: Option<&'static str>,
    /// How a client shows its documents: what it says of the kind, then
    /// of its fields.
    about: &'static [(About, &'static str)],
    marks: &'static [(&'static str, Mark, &'static str)],
}

impl Kind {
    pub const fn new(
        r#type: &'static str,
        description: &'static str,
        shape: &'static Shape,
    ) -> Self {
        assert!(store::names::is_type(r#type), "invalid configuration type");
        if description.is_empty() {
            panic!("a config kind says what it is");
        }
        if !explained(shape) {
            panic!("each field of a config kind says what it's for");
        }
        Self {
            r#type,
            description,
            shape,
            links: &[],
            grants: &[],
            observation: None,
            about: &[],
            marks: &[],
        }
    }

    /// The same kind, the fields `links` names marked as holding
    /// addresses, as [`Described::linked`] marks a state type's: published
    /// in its schema for whoever walks links. A document is served as it
    /// was applied, and nothing in it is ever hidden. A field its shape
    /// doesn't hold, or a mark that is none of `record`, `condition` or a
    /// type's name, fails the build.
    pub const fn linked(self, links: &'static [(&'static str, &'static str)]) -> Self {
        let mut at = 0;
        while at < links.len() {
            if !in_shape(self.shape, links[at].0.as_bytes(), 0) {
                panic!("a config kind marks only fields its shape holds");
            }
            if !store::links::is_mark(links[at].1) {
                panic!("a link mark is record, condition or a type's name");
            }
            at += 1;
        }
        Self { links, ..self }
    }

    /// The same kind, the fields `grants` names marked `grants: x`: each
    /// names intents, by type, that a program declaring `delegate`, of the
    /// kind's namespace, may apply when it acts for a document of the kind
    /// (`store::server::OnBehalf::Document`), with `x` on each and nothing
    /// else. The intake admits such a document only if its signer holds
    /// that. A field its shape doesn't hold fails the build.
    pub const fn granting(self, grants: &'static [&'static str]) -> Self {
        let mut at = 0;
        while at < grants.len() {
            if !in_shape(self.shape, grants[at].as_bytes(), 0) {
                panic!("a config kind marks only fields its shape holds");
            }
            at += 1;
        }
        Self { grants, ..self }
    }

    /// Name the state collection that reports on documents of this kind.
    /// A document can have many observations, each with its own ID.
    pub const fn observed_by(self, ty: &'static str) -> Self {
        assert!(
            store::names::is_type(ty),
            "an observation names an exact type"
        );
        Self {
            observation: Some(ty),
            ..self
        }
    }

    /// How a client shows documents of this kind, as
    /// [`Described::published`] says it for a state type's records: `about`
    /// on the kind, such as the tab they're on, and `marks` on its fields.
    /// A field its shape doesn't hold fails the build.
    pub const fn shown(
        self,
        about: &'static [(About, &'static str)],
        marks: &'static [(&'static str, Mark, &'static str)],
    ) -> Self {
        let mut at = 0;
        while at < marks.len() {
            if !in_shape(self.shape, marks[at].0.as_bytes(), 0) {
                panic!("a config kind marks only fields its shape holds");
            }
            at += 1;
        }
        Self {
            about,
            marks,
            ..self
        }
    }

    /// What the kind publishes as its schema after its class: its
    /// description, how a client shows it, then its shape's fields, each
    /// marked field with its `link`, `grants` and marks.
    pub fn published(&self) -> String {
        let mut value = render(self.shape);
        for (path, mark) in self.links {
            put_at(&mut value, path, store::links::MARK, mark);
        }
        for path in self.grants {
            put_at(&mut value, path, store::links::GRANTS, "x");
        }
        for (path, mark, text) in self.marks {
            put_at(&mut value, path, mark.word(), text);
        }
        let Value::Map(rest) = value else {
            unreachable!("render gives a map")
        };
        let mut entries = vec![(
            "description".to_owned(),
            Value::Scalar(self.description.to_owned()),
        )];
        for (key, text) in self.about {
            entries.push((key.word().to_owned(), Value::Scalar((*text).to_owned())));
        }
        if let Some(ty) = self.observation {
            entries.push(("observed-by".to_owned(), Value::Scalar(ty.to_owned())));
        }
        entries.extend(rest);
        crate::yaml::render(&Value::Map(entries))
    }

    pub const fn r#type(&self) -> &'static str {
        self.r#type
    }

    pub const fn description(&self) -> &'static str {
        self.description
    }

    pub const fn shape(&self) -> &'static Shape {
        self.shape
    }
}

/// Whether every field `shape` holds, at any depth, says what it's for.
const fn explained(shape: &Shape) -> bool {
    match shape {
        Shape::List(item) => explained(item),
        Shape::Map(fields) => {
            let mut at = 0;
            while at < fields.len() {
                if fields[at].description.is_empty() || !explained(&fields[at].shape) {
                    return false;
                }
                at += 1;
            }
            true
        }
        _ => true,
    }
}

/// A state type, described: what it is, in a line, and each of its fields.
/// The only way to make one is [`Described::new`], which refuses, at build
/// time in a `const`, a type or a field that doesn't say what it is, or a
/// field named twice: so a type that doesn't describe itself doesn't
/// compile.
#[derive(Clone, Copy)]
pub struct Described {
    r#type: &'static str,
    description: &'static str,
    fields: &'static [Observed],
    /// The fields that hold another record's address, each with its `link`
    /// mark (`store::links`): `record`, `condition` or a type's name.
    links: &'static [(&'static str, &'static str)],
}

/// What a type's schema may say at its top about how a client shows its
/// records, and a state type's about how they're kept: each variant is a
/// part's top-level word in `store::described::WORDS`, so a misspelled key
/// does not compile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum About {
    /// This writer publishes versioned definitions.
    Library,
    /// A line on the console's Node tab under this label (`line`).
    Line,
    /// A row of a table on a tab of this name (`tab`).
    Tab,
    /// What a client calls one of its records (`label`), where the kind's
    /// name won't do.
    Label,
    /// Record individual entries, and whether signed changes may cite them.
    History,
    /// Exact persisted declarations whose records the writer still understands.
    Predecessors,
    /// The order in which the persisted snapshot drops records.
    Retention,
}

impl About {
    /// Every variant, for tests that tie this enum to `store::described::WORDS`.
    pub const ALL: [Self; 7] = [
        Self::Line,
        Self::Tab,
        Self::Label,
        Self::History,
        Self::Predecessors,
        Self::Retention,
        Self::Library,
    ];

    /// The schema word this variant writes.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Library => "library",
            Self::Line => "line",
            Self::Tab => "tab",
            Self::Label => "label",
            Self::History => "history",
            Self::Predecessors => "predecessors",
            Self::Retention => "retention",
        }
    }
}

/// A field's metadata word in a type's schema: each variant is a part's
/// field word in `store::described::WORDS`, so a misspelled key does not
/// compile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// The field's unit (`unit`), such as `bytes`, `s`, or `unix-seconds`.
    Unit,
    /// Whether a client shows the field by default (`shown: yes`).
    Shown,
    /// The words a client shows for the field in place of its name
    /// (`label`); on a yes-or-no field, what a yes says.
    Label,
    /// Comma-separated values (or `*`) the console marks good (`good`).
    Good,
    /// One exact successful value for a completed observation of the source revision.
    Confirms,
    /// Comma-separated values (or `*`) the console marks bad (`bad`).
    Bad,
    /// Another field of the same schema this field counts up toward (`progress`).
    Progress,
    /// Whether an anonymized export may carry this field (`shareable`).
    Shareable,
    /// Discard a record with this field value first within its priority.
    DiscardFirst,
    /// How the publisher relates to the subjects of this link.
    Relation,
}

impl Mark {
    /// Every variant, for tests that tie this enum to `store::described::WORDS`.
    pub const ALL: [Self; 10] = [
        Self::Relation,
        Self::Confirms,
        Self::Unit,
        Self::Shown,
        Self::Label,
        Self::Good,
        Self::Bad,
        Self::Progress,
        Self::Shareable,
        Self::DiscardFirst,
    ];

    /// The schema word this variant writes.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Unit => "unit",
            Self::Shown => "shown",
            Self::Label => "label",
            Self::Good => "good",
            Self::Confirms => store::telemetry::CONFIRMS,
            Self::Bad => "bad",
            Self::Progress => "progress",
            Self::Shareable => "shareable",
            Self::DiscardFirst => "discard-first",
            Self::Relation => store::links::RELATION,
        }
    }
}

/// The unit mark (`unit: unix-seconds`) of a field that holds a moment as
/// seconds since the Unix epoch, so every client shows it as the date and
/// time it is, not a number.
pub const UNIX_SECONDS: &str = "unix-seconds";

/// A namespace, described: its name, and what it is in a line. Every
/// writer in a namespace names the same one, and says the conditions it
/// sets there with it ([`Namespace::describe`]); the store refuses a
/// differing description of either, and a condition no writer declared.
#[derive(Clone, Copy, Debug)]
pub struct Namespace {
    name: &'static str,
    description: &'static str,
}

impl Namespace {
    /// Refused, at build time in a `const`, without a description.
    pub const fn new(name: &'static str, description: &'static str) -> Self {
        if name.is_empty() || description.is_empty() {
            panic!("a namespace says what it is");
        }
        Self { name, description }
    }

    pub const fn name(&self) -> &'static str {
        self.name
    }

    pub const fn description(&self) -> &'static str {
        self.description
    }

    /// Tells the store, through `client`, what the namespace is and each of
    /// `conditions` the client sets there, before it sets any.
    pub fn describe(
        &self,
        client: &mut store::client::Client,
        conditions: &[Condition],
    ) -> store::client::Result<()> {
        let conditions: Vec<(&str, &str)> =
            conditions.iter().map(|c| (c.name, c.description)).collect();
        client.describe(self.name, self.description, &conditions)
    }
}

/// A condition, described: its name in its namespace, and what it says
/// when it holds. Refused, at build time in a `const`, without a
/// description.
#[derive(Clone, Copy, Debug)]
pub struct Condition {
    name: &'static str,
    description: &'static str,
}

impl Condition {
    pub const fn new(name: &'static str, description: &'static str) -> Self {
        if name.is_empty() || description.is_empty() {
            panic!("a condition says what it is");
        }
        Self { name, description }
    }

    pub const fn name(&self) -> &'static str {
        self.name
    }
}

/// A record's fields as read back through its type's [`Described`]: each
/// named by a [`Name`], as [`Described::field`] gives it.
pub struct Fields {
    described: Described,
    read: store::Read,
}

impl Fields {
    /// The first value of `field`: its text, or its list's first item.
    pub fn get(&self, field: Name) -> Option<&str> {
        self.read.get(self.described.name(field))
    }

    /// Every value of `field`: its text, or each item of its list.
    pub fn all(&self, field: Name) -> impl Iterator<Item = &str> {
        self.read.all(self.described.name(field))
    }

    /// The value of `field`, as it is: text, a list or a map.
    pub fn value(&self, field: Name) -> Option<&Value> {
        self.read.value(self.described.name(field))
    }

    /// Its fields whose text has line breaks, each a name and its text, as
    /// sections were.
    pub fn sections(&self) -> Vec<(String, String)> {
        self.read.sections()
    }

    /// Its cause.
    pub fn source(&self) -> Option<&str> {
        self.read.source()
    }

    /// Adds `value` as `field`'s next item: a list's, or its first.
    pub fn push(&mut self, field: Name, value: String) {
        let name = self.described.name(field);
        let item = Value::Scalar(value);
        match self.read.values.iter_mut().find(|(n, _)| n == name) {
            Some((_, Value::List(items))) => items.push(item),
            Some((_, old)) => {
                let first = std::mem::replace(old, Value::List(Vec::new()));
                *old = Value::List(vec![first, item]);
            }
            None => {
                let list = matches!(self.described.fields[field.index].shape, Shape::List(_));
                let value = if list { Value::List(vec![item]) } else { item };
                self.insert(name, value);
            }
        }
    }

    /// Sets `field` to `value`, in its place, or before its cause when it
    /// has none.
    pub fn set(&mut self, field: Name, value: String) {
        self.read.set(self.described.name(field), value);
    }

    /// Drops `field`.
    pub fn remove(&mut self, field: Name) {
        let name = self.described.name(field);
        self.read.values.retain(|(n, _)| n != name);
    }

    /// Puts a field of text named `name` before the first whose name starts
    /// with `before`, or before its cause when none does.
    pub fn insert_section(&mut self, before: &str, name: String, text: String) {
        let at = self
            .read
            .values
            .iter()
            .position(|(other, _)| other.starts_with(before) || other == "source")
            .unwrap_or(self.read.values.len());
        self.read.values.insert(at, (name, Value::Scalar(text)));
    }

    /// `value` as `name`, before the cause.
    fn insert(&mut self, name: &str, value: Value) {
        let at = self
            .read
            .values
            .iter()
            .position(|(other, _)| other == "source")
            .unwrap_or(self.read.values.len());
        self.read.values.insert(at, (name.to_owned(), value));
    }

    /// The record as read, with its edits, as the store takes it.
    pub fn into_written(self) -> store::Written {
        store::door::read(self.read)
    }
}

/// One of a described type's fields, as [`Described::field`] gives it:
/// the one way to name a field to [`Described::render`] and
/// [`Described::read`].
#[derive(Clone, Copy, Debug)]
pub struct Name {
    r#type: &'static str,
    index: usize,
}

impl Described {
    /// `r#type`, which is `description`, with `fields`. In a `const`, a
    /// missing description, or a field named twice, fails the build naming
    /// it.
    pub const fn new(
        r#type: &'static str,
        description: &'static str,
        fields: &'static [Observed],
    ) -> Self {
        assert!(store::names::is_template(r#type), "invalid observed type");
        if description.is_empty() {
            panic!("a described type says what it is");
        }
        let mut at = 0;
        while at < fields.len() {
            if fields[at].description.is_empty() {
                panic!("each field of a described type says what it is");
            }
            let mut other = at + 1;
            while other < fields.len() {
                if same(fields[at].name, fields[other].name) {
                    panic!("a described type names each field once");
                }
                other += 1;
            }
            at += 1;
        }
        Self {
            r#type,
            description,
            fields,
            links: &[],
        }
    }

    /// The same type, its fields `links` names marked as holding addresses,
    /// each `(field, mark)`: `record`, `condition` or a type's name, as
    /// `store::links` reads them. A field is named by its path, its name
    /// and, below it, each field's, with dots: `run.model` in the map `run`,
    /// `turns.record` in each map of the list `turns`. A field it doesn't
    /// describe, or a mark that is none of those, fails the build.
    pub const fn linked(self, links: &'static [(&'static str, &'static str)]) -> Self {
        let mut at = 0;
        while at < links.len() {
            let path = links[at].0.as_bytes();
            let end = part_end(path, 0);
            let mut found = false;
            let mut field = 0;
            while field < self.fields.len() {
                if same_part(self.fields[field].name, path, 0, end)
                    && if end == path.len() {
                        holds_address(&self.fields[field].shape)
                    } else {
                        in_shape(&self.fields[field].shape, path, end + 1)
                    }
                {
                    found = true;
                }
                field += 1;
            }
            if !found {
                panic!("a described type marks only fields it describes");
            }
            if !store::links::is_mark(links[at].1) {
                panic!("a link mark is record, condition or a type's name");
            }
            at += 1;
        }
        Self { links, ..self }
    }

    pub fn r#type(&self) -> &'static str {
        self.r#type
    }

    pub fn description(&self) -> &'static str {
        self.description
    }

    pub fn fields(&self) -> &'static [Observed] {
        self.fields
    }

    /// An answer to an intent, its `<intent>.state`, described as
    /// [`new`](Self::new) does: it describes `phase`, `reason` and
    /// `requester` too, which [`answer`](Self::answer) and
    /// [`failed`](Self::failed) write, or the build fails.
    pub const fn new_answer(
        r#type: &'static str,
        description: &'static str,
        fields: &'static [Observed],
    ) -> Self {
        let described = Self::new(r#type, description, fields);
        described.field("phase");
        described.field("reason");
        described.field("requester");
        described
    }

    /// The field named `name`, the one way to name a field to
    /// [`render`](Self::render): panics naming it if the type doesn't
    /// describe it, so asked in a `const`, as writers ask, a misspelled
    /// field fails the build.
    pub const fn field(&self, name: &str) -> Name {
        let mut at = 0;
        while at < self.fields.len() {
            if same(self.fields[at].name, name) {
                return Name {
                    r#type: self.r#type,
                    index: at,
                };
            }
            at += 1;
        }
        panic!("a described type writes only the fields it describes")
    }

    /// The name of `field`, one of its own.
    pub fn name(&self, field: Name) -> &'static str {
        assert!(
            same(field.r#type, self.r#type),
            "{} names a field of {}",
            self.r#type,
            field.r#type
        );
        self.fields[field.index].name
    }

    /// The field named `name`, when the name is only known as it runs, such
    /// as one made from another type's field: none if it doesn't describe
    /// it. Prefer [`field`](Self::field), which the build checks.
    pub fn named(&self, name: &str) -> Option<Name> {
        self.fields
            .iter()
            .position(|f| f.name == name)
            .map(|index| Name {
                r#type: self.r#type,
                index,
            })
    }

    /// A record of the type: its fields, `lines` by name in their order
    /// (a field given again, or one whose shape is a list, is a list), then
    /// its cause. The one way a record of a type with fields reaches
    /// `create` and `update`.
    pub fn write(&self, lines: &[(Name, String)], source: &str) -> store::Written {
        store::door::values(self.by_name(lines), Some(source.to_owned()))
    }

    /// A record of this type with fields of text besides: its fields by
    /// name, then each of `sections`, a name and its text as it is, then its
    /// cause, if one.
    pub fn write_sections(
        &self,
        lines: &[(Name, String)],
        source: Option<&str>,
        sections: Vec<(String, String)>,
    ) -> store::Written {
        let mut values = self.by_name(lines);
        values.extend(
            sections
                .into_iter()
                .map(|(name, text)| (name, Value::Scalar(text))),
        );
        store::door::values(values, source.map(str::to_owned))
    }

    /// A record of the type with no cause: for one whose cause is the call
    /// it lives for, such as an API grant, and nothing in the store.
    pub fn write_fields(&self, lines: &[(Name, String)]) -> store::Written {
        store::door::values(self.by_name(lines), None)
    }

    /// Report progress or an outcome at the request's declared result address.
    /// `phase`, then `lines`, its own fields as it has them, then who asked,
    /// `requester`, and its `source`, the intent. Every answer type
    /// describes `phase`, `reason` and `requester`.
    pub fn write_answer(
        &self,
        phase: &str,
        lines: &[(Name, String)],
        requester: &str,
        source: &str,
    ) -> store::Written {
        let named = |name: &str| {
            self.named(name)
                .unwrap_or_else(|| panic!("{} is an answer: it describes {name}", self.r#type))
        };
        let mut all = vec![(named("phase"), phase.to_owned())];
        all.extend_from_slice(lines);
        all.push((named("requester"), requester.to_owned()));
        self.write(&all, source)
    }

    /// An answer that failed, as [`write_answer`](Self::write_answer)
    /// writes it: its `reason`.
    pub fn write_failed(&self, why: &str, requester: &str, source: &str) -> store::Written {
        let reason = self
            .named("reason")
            .unwrap_or_else(|| panic!("{} is an answer: it describes reason", self.r#type));
        self.write_answer("failed", &[(reason, why.to_owned())], requester, source)
    }

    /// `text` as a record of this type: for a type described with no fields,
    /// whose text isn't fields (a history blob, a document, a note), as it
    /// is; for one with fields, a record's YAML made elsewhere, refused if
    /// it names a field the type doesn't describe.
    pub fn write_text(&self, text: String) -> Result<store::Written, String> {
        if self.fields.is_empty() {
            return Ok(store::door::text(text));
        }
        let read = store::Read::of(text.as_bytes());
        if let Some((name, _)) = read
            .values
            .iter()
            .find(|(name, _)| name != "source" && self.named(name).is_none())
        {
            return Err(format!("{} describes no field {name}", self.r#type));
        }
        Ok(store::door::read(read))
    }

    /// The fields of `spec`, a record of this type, each a value by name
    /// (a list's items each), its cause and any field it doesn't describe
    /// left out: to write it again with edits.
    pub fn fields_in(&self, spec: &[u8]) -> Vec<(Name, String)> {
        store::Read::of(spec)
            .fields()
            .into_iter()
            .filter_map(|(name, value)| Some((self.named(&name)?, value)))
            .collect()
    }

    /// The fields of `text`, `<field>=<value>` lines written elsewhere,
    /// such as a file another program keeps (init's status files, the
    /// kernel's uevents), as this type names them, for a record of this
    /// type that carries them on. Refused, naming it, if a line names a
    /// field the type doesn't describe; a `source=` line is left out.
    pub fn fields_of(&self, text: &str) -> Result<Vec<(Name, String)>, String> {
        text.lines()
            .filter_map(|line| line.split_once('='))
            .filter(|(key, _)| *key != "source")
            .map(|(key, value)| {
                self.named(key)
                    .map(|name| (name, value.to_owned()))
                    .ok_or_else(|| format!("{} describes no field {key}", self.r#type))
            })
            .collect()
    }

    /// The fields of `text`, a YAML file another program keeps (init's
    /// status files), as this type names them, for a record of this type
    /// that carries them on: a list's items each. Refused, naming it, if it
    /// isn't YAML or gives a field the type doesn't describe; its `source`
    /// is left out.
    pub fn fields_of_file(&self, text: &str) -> Result<Vec<(Name, String)>, String> {
        let read = store::Read::of(text.as_bytes());
        if read.values.is_empty() && !text.trim().is_empty() {
            return Err(format!("{}: it is not YAML", self.r#type));
        }
        read.fields()
            .into_iter()
            .map(|(key, value)| {
                self.named(&key)
                    .map(|name| (name, value))
                    .ok_or_else(|| format!("{} describes no field {key}", self.r#type))
            })
            .collect()
    }

    /// The fields of `spec`, a record of this type, by name: the mirror of
    /// [`write`](Self::write), so a field it doesn't describe can't be read
    /// by mistake.
    pub fn read_record(&self, spec: &[u8]) -> Fields {
        Fields {
            described: *self,
            read: store::Read::of(spec),
        }
    }

    /// `lines` with each field's name, as the store takes them: a field
    /// given more than once, or whose shape is a list, as a list.
    fn by_name(&self, lines: &[(Name, String)]) -> Vec<(String, Value)> {
        let mut values: Vec<(String, Value)> = Vec::new();
        for (name, text) in lines {
            assert!(
                same(name.r#type, self.r#type),
                "{} names a field of {}",
                self.r#type,
                name.r#type
            );
            let field = &self.fields[name.index];
            let item = Value::Scalar(text.clone());
            match values.iter_mut().find(|(other, _)| other == field.name) {
                Some((_, Value::List(items))) => items.push(item),
                Some((_, first)) => {
                    // Given again, it's a list, and its type should say so.
                    debug_assert!(
                        false,
                        "{}'s {} is given more than once: its shape is a list",
                        self.r#type, field.name
                    );
                    let first = std::mem::replace(first, Value::List(Vec::new()));
                    if let Some((_, Value::List(items))) =
                        values.iter_mut().find(|(other, _)| other == field.name)
                    {
                        items.extend([first, item]);
                    }
                }
                None if matches!(field.shape, Shape::List(_)) => {
                    values.push((field.name.to_owned(), Value::List(vec![item])));
                }
                None => values.push((field.name.to_owned(), item)),
            }
        }
        values
    }

    /// The value of `field` in `spec`, one of its records: its text, or its
    /// list's first item.
    pub fn read(&self, spec: &str, field: Name) -> Option<String> {
        self.lines(spec, field).into_iter().next()
    }

    /// Every value of `field` in `spec`: its text, or each item of its
    /// list.
    pub fn lines(&self, spec: &str, field: Name) -> Vec<String> {
        assert!(
            same(field.r#type, self.r#type),
            "{} reads a field of {}",
            self.r#type,
            field.r#type
        );
        store::Read::of(spec.as_bytes())
            .all(self.fields[field.index].name)
            .map(str::to_owned)
            .collect()
    }

    /// What it publishes after its class: its description, then what
    /// [`observed_about`] gives of `about`, its fields and `metadata`.
    pub fn published(&self, about: &[(About, &str)], metadata: &[(&str, Mark, &str)]) -> String {
        self.published_in(crate::foundation::catalog(), about, metadata)
            .expect("fields use the declared distribution vocabulary")
    }

    /// Compile an author's declarations against the catalog accepted for
    /// this component. The store separately checks the writer and schema.
    pub fn published_in(
        &self,
        catalog: &crate::foundation::Catalog,
        about: &[(About, &str)],
        metadata: &[(&str, Mark, &str)],
    ) -> Result<String, String> {
        let mut keys = vec![("description", self.description)];
        keys.extend(about.iter().map(|(key, value)| (key.word(), *value)));
        let mut marks: Vec<(&str, &str, &str)> = metadata
            .iter()
            .map(|(field, key, value)| (*field, key.word(), *value))
            .collect();
        marks.extend(
            self.links
                .iter()
                .map(|(field, mark)| (*field, store::links::MARK, *mark)),
        );
        observed_about(catalog, &keys, self.fields, &marks)
    }
}

/// Where the part of `path` that starts at `from` ends: at its next `.`,
/// or at its end.
const fn part_end(path: &[u8], from: usize) -> usize {
    let mut at = from;
    while at < path.len() && path[at] != b'.' {
        at += 1;
    }
    at
}

/// Whether `name` is `path[from..to]`, in a `const`.
const fn same_part(name: &str, path: &[u8], from: usize, to: usize) -> bool {
    let name = name.as_bytes();
    if name.len() != to - from {
        return false;
    }
    let mut at = 0;
    while at < name.len() {
        if name[at] != path[from + at] {
            return false;
        }
        at += 1;
    }
    true
}

/// Whether `shape` holds the field `path[from..]` names, one that can hold
/// an address: a list's items' shape stands for the list, and each part
/// is a field of a map.
const fn in_shape(shape: &Shape, path: &[u8], from: usize) -> bool {
    match shape {
        Shape::List(item) => in_shape(item, path, from),
        Shape::Map(fields) => {
            let end = part_end(path, from);
            let mut at = 0;
            while at < fields.len() {
                if same_part(fields[at].name, path, from, end)
                    && if end == path.len() {
                        holds_address(&fields[at].shape)
                    } else {
                        in_shape(&fields[at].shape, path, end + 1)
                    }
                {
                    return true;
                }
                at += 1;
            }
            false
        }
        _ => false,
    }
}

/// Whether a field of `shape` can hold an address: a value, or a list of
/// values; a mark on a map, or on a list of maps or of lists, would say
/// nothing, as `store::links::holds_address` reads a published one.
const fn holds_address(shape: &Shape) -> bool {
    match shape {
        Shape::Map(_) => false,
        Shape::List(item) => !matches!(item, Shape::Map(_) | Shape::List(_)),
        _ => true,
    }
}

/// Puts `key: value` on the field `path` names in `rendered`, a rendered
/// shape (`render`, or a state type's published fields), before its
/// `required` or `description`: into a map's `fields`, and through a
/// list's `items`.
fn put_at(rendered: &mut Value, path: &str, key: &str, value: &str) {
    let mut parts = path.split('.');
    let Some(first) = parts.next() else {
        return;
    };
    let rest: Vec<&str> = parts.collect();
    let Value::Map(entries) = rendered else {
        return;
    };
    // A list stands for its items' shape.
    if !entries.iter().any(|(k, _)| k == "fields") {
        if let Some((_, items)) = entries.iter_mut().find(|(k, _)| k == "items") {
            put_at(items, path, key, value);
        }
        return;
    }
    let Some((_, Value::List(fields))) = entries.iter_mut().find(|(k, _)| k == "fields") else {
        return;
    };
    for field in fields.iter_mut() {
        if field.get("name").and_then(Value::as_str) != Some(first) {
            continue;
        }
        if rest.is_empty() {
            if let Value::Map(entries) = field {
                let place = entries
                    .iter()
                    .position(|(k, _)| k == "required" || k == "description")
                    .unwrap_or(entries.len());
                entries.insert(place, (key.to_owned(), Value::Scalar(value.to_owned())));
            }
        } else {
            put_at(field, &rest.join("."), key, value);
        }
        return;
    }
}

/// Whether `a` and `b` are the same text, in a `const`.
const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut at = 0;
    while at < a.len() {
        if a[at] != b[at] {
            return false;
        }
        at += 1;
    }
    true
}

/// What a state type publishes after its class, as [`Described::published`]
/// gives it, the one way to reach this: `about` on the type itself, each
/// `(key, value)`, before its fields, as config kinds' are, each with
/// `value: fact` or `value: measurement` and its `metadata`, each `(field,
/// key, value)`, after its nature (such as `progress: size` on a
/// download's `bytes`, or `unit: bytes`). `about` says how a client
/// shows its records without knowing the type, such as `line: Time` (a line on the node's page for
/// each record) or `tab: Models` (a row in a table of that name). Its
/// fields' marks say which of them it shows (`shown: yes`) and which
/// values are good or bad (`good: <value>`, `bad: <value>`, `*` for any).
fn observed_about(
    catalog: &crate::foundation::Catalog,
    about: &[(&str, &str)],
    fields: &[Observed],
    metadata: &[(&str, &str, &str)],
) -> Result<String, String> {
    let text = |text: &str| Value::Scalar(text.to_owned());
    let fields = fields
        .iter()
        .map(|field| {
            let mut entries = vec![("name".to_owned(), text(field.name))];
            let Value::Map(shape) = render(&field.shape) else {
                unreachable!("render gives a map")
            };
            entries.extend(shape);
            let mut mark = |key: &str, value: &str| entries.push((key.to_owned(), text(value)));
            let (meaning, comparison) = match field.nature {
                Nature::Fact => (standard::FACT, None),
                Nature::Measurement => (standard::READING, None),
                Nature::Defined(meaning, compare) => (meaning, Some(compare)),
                Nature::Counter(_, compare) | Nature::Rate(_, compare) => {
                    (standard::READING, Some(compare))
                }
            };
            let root = catalog.nature(meaning)?;
            mark("value", root.key.name);
            if meaning != root {
                mark("meaning", &meaning.key.address());
            }
            let default = Comparison::resolve(root.key.name, None)
                .ok_or_else(|| format!("{} lacks a comparison", field.name))?;
            let policy = comparison.unwrap_or(default);
            let rule = catalog.comparison(policy)?;
            if policy != default {
                mark("compare", rule.key.name);
            }
            match field.nature {
                Nature::Counter(unit, _) => {
                    let count = catalog.count(unit)?;
                    mark("unit", count.unit.name);
                    mark("unit-definition", &count.unit.address());
                }
                Nature::Rate(source, _) => {
                    let Some(Nature::Counter(unit, _)) =
                        fields.iter().find(|f| f.name == source).map(|f| f.nature)
                    else {
                        return Err(format!("{} needs a counter named {source}", field.name));
                    };
                    let count = catalog.count(unit)?;
                    mark(
                        "unit",
                        &crate::foundation::counter::rate_unit(count.unit.name),
                    );
                    mark("rate-of", source);
                }
                _ => {}
            }
            for (_, key, value) in metadata.iter().filter(|(name, ..)| *name == field.name) {
                entries.push(((*key).to_owned(), text(value)));
            }
            // A mark below the field, at its path.
            let mut field_value = Value::Map(entries);
            let below = format!("{}.", field.name);
            for (name, key, value) in metadata {
                if let Some(path) = name.strip_prefix(&below) {
                    put_at(&mut field_value, path, key, value);
                }
            }
            let Value::Map(mut entries) = field_value else {
                unreachable!("a field is a map")
            };
            entries.push(("description".to_owned(), text(field.description)));
            Ok(Value::Map(entries))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut entries: Vec<(String, Value)> = about
        .iter()
        .map(|(key, value)| ((*key).to_owned(), text(value)))
        .collect();
    entries.push(("type".to_owned(), text("map")));
    entries.push(("fields".to_owned(), Value::List(fields)));
    Ok(crate::yaml::render(&Value::Map(entries)))
}

/// One of a described type's fields, named at build time:
/// `field!(LINK_STATE, "mtu")` is `const { LINK_STATE.field("mtu") }`, so a
/// field the type doesn't describe fails the build.
#[macro_export]
macro_rules! field {
    ($described:expr, $name:literal) => {
        const { $described.field($name) }
    };
}
