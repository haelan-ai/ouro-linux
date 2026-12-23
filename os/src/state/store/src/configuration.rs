// SPDX-License-Identifier: MPL-2.0

//! The configuration protocol shared by the intake and the store.
//!
//! These are the existing wire identities of the owner's inputs and
//! outputs. A displayed facet never selects the configuration judge.

/// What each apply that took was, as the intake saw it, under the apply's
/// number, for the history to record: `requester=`, `time=` (seconds since
/// the Unix epoch), `intent=` the intent's address if it was one, a
/// `verdict=` line a document, then a line `---` and the whole config
/// after it. The intake keeps the latest few.
pub const APPLIED: &str = Role::Applied.pattern();

pub use protocol::configuration::{Bindings, CURRENT, Role};
use yaml::Value;

/// Present the wire identity as separate API fields. Keep the entire
/// tail of a generated view. Admission still validates document facets.
pub fn record_api(ty: &str) -> Value {
    let (ns, tail) = protocol::names::split(ty);
    let parts = std::iter::once(ns).chain(tail.splitn(3, '.'));
    Value::Map(
        ["namespace", "kind", "version", "facet"]
            .into_iter()
            .zip(parts)
            .map(|(key, part)| (key.to_owned(), Value::Scalar(part.to_owned())))
            .collect(),
    )
}

/// A document built from an exact published type and its fields.
pub fn record_document(ty: &str, spec: Value) -> String {
    yaml::render(&Value::Map(vec![
        ("api".to_owned(), record_api(ty)),
        ("spec".to_owned(), spec),
    ]))
}

/// A document and every embedded copy of it refer to the same schema.
pub fn document_type(ns: &str, kind: &str, version: &str, facet: Option<&str>) -> String {
    match facet {
        Some(facet) => format!("{ns}.{kind}.{version}.{facet}"),
        None => format!("{ns}.{kind}.{version}"),
    }
}

/// A document waiting for its owner's verdict, in its owner's namespace,
/// by the namespace's own name (`network.Proposal.v1.state/...`), under
/// the ID `<apply>.<n>.<total>`: the apply's number, the document's place
/// among that namespace's in it, and how many that is, so an owner knows
/// when it has seen them all. Its text is `proposal`'s: the document,
/// then what its expressions read.
pub fn proposal_type(namespace: &str) -> String {
    CURRENT.address(namespace, Role::Proposal)
}
/// An owner's verdict on a proposal, `<namespace>.Verdict.v1.state` in its own
/// namespace, under the proposal's ID: `verdict: accept`, or `verdict:
/// reject` and `why`. Only the namespace's declared judge may claim it.
pub fn verdict_type(namespace: &str) -> String {
    CURRENT.address(namespace, Role::Verdict)
}

/// A document with expressions, expanded, in its owner's namespace
/// by the namespace's own name
/// (`network.Expanded.v1.state/network.Hostname.v1.configuration`), under the
/// document's ID: what its owner acts on. See `expression`.
pub fn expanded_type(namespace: &str) -> String {
    CURRENT.address(namespace, Role::Expanded)
}

/// A document with expressions as its owner last accepted it, expanded,
/// `<namespace>.Accepted.v1.effective` in the owner's own namespace, under the
/// document's ID: what stands when its live values no longer pass. See
/// `owner::Owner::documents`.
pub fn accepted_type(namespace: &str) -> String {
    CURRENT.address(namespace, Role::Accepted)
}
/// An owner's rule, `<namespace>.Rule.v1.definition` in its own namespace, by name:
/// its spec is `description=` what the rule requires, in a line, and
/// `kinds=` the config types that can satisfy it, joined by commas. See
/// `owner::Rule`.
pub fn rule_type(namespace: &str) -> String {
    CURRENT.address(namespace, Role::Rule)
}
/// Whether an owner's rule holds now, against the namespace's config in
/// force and what the node has, `<namespace>.Rule.v1.condition` in its own
/// namespace, by the rule's name: `holds=true` or `holds=false` with
/// `why=` what it requires. Judged again whenever the owner's plugin reads
/// its documents.
pub fn rule_state_type(namespace: &str) -> String {
    CURRENT.address(namespace, Role::RuleState)
}

/// The grammar shared by a configuration owner and the document reader.
/// Parsing a document address alone cannot establish that it is a setting.
pub fn document_name<'a>(
    namespace: &str,
    ty: &'a str,
) -> Option<(&'a str, &'a str, Option<&'a str>)> {
    let (owner, kind, version, facet) = crate::names::versioned(ty)?;
    (owner == namespace && facet.is_none_or(is_facet)).then_some((kind, version, facet))
}

/// Whether `word` can be a facet: one lowercase word, and not one the
/// store gives its own meaning, `state` (what the node writes) or `schema`.
pub fn is_facet(word: &str) -> bool {
    !word.is_empty()
        && word.bytes().all(|b| b.is_ascii_lowercase())
        && !matches!(word, "state" | "schema")
}

pub use protocol::record::{DEFAULT_ID as ONLY, DocumentId};

/// History carries a document ID. Resolve it under the same grammar as intake.
/// A bare type names the unnamed record.
pub fn document_key(text: &str) -> Option<crate::Key> {
    let document = DocumentId::parse(text)?;
    let key = document.key();
    document_name(key.namespace(), &key.r#type)?;
    Some(key)
}

/// An intake merges the requested edits with the settings already in force.
/// The review takes this complete set. Erasing a namespace deliberately has
/// its own form so an accidentally empty input can never mean "remove all."
pub enum Change {
    Settings(Vec<Setting>),
    Clear(String),
}

/// The owner reads the document and its expression inputs. The underlying
/// setting retains the expression so that it can respond to later readings.
/// Its namespace comes from the published type and its ID from the spec.
pub struct Setting {
    pub r#type: String,
    pub spec: Value,
    pub references: Vec<Reference>,
}

/// The document reader and review must agree on which record this names.
pub fn setting_name(spec: &Value) -> Result<Option<String>, String> {
    if !matches!(spec, Value::Map(_)) {
        return Err("`spec` holds the thing's fields".to_owned());
    }
    if spec
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(|name| name.contains("${"))
    {
        return Err("`spec.name` can't hold an expression: it is the document's ID".to_owned());
    }
    Ok(match spec.get("name") {
        None => None,
        Some(name) => Some(
            name.as_str()
                .filter(|name| DocumentId::valid_name(name))
                .ok_or("`spec.name` must be a name without whitespace, / or #. The names default and * are reserved")?
                .to_owned(),
        ),
    })
}

/// The proposal that empties `namespace`: it holds no document, so it
/// says which namespace it is for.
pub fn emptied(namespace: &str) -> String {
    format!("emptied: {namespace}\n")
}

/// A value a proposal's document reads through an expression, as its
/// applier saw it: the record's type and ID, its field and the value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub r#type: String,
    pub id: String,
    pub field: String,
    pub value: String,
}

/// A proposal's text: its document, then, when its expressions read
/// anything, a second YAML document, `references`, a map of `type`, `id`,
/// `field` and `value` each.
pub fn proposal(document: &str, references: &[Reference]) -> String {
    if references.is_empty() {
        return document.to_owned();
    }
    let text = |text: &str| yaml::Value::Scalar(text.to_owned());
    let read = references
        .iter()
        .map(|reference| {
            yaml::Value::Map(vec![
                ("type".to_owned(), text(&reference.r#type)),
                ("id".to_owned(), text(&reference.id)),
                ("field".to_owned(), text(&reference.field)),
                ("value".to_owned(), text(&reference.value)),
            ])
        })
        .collect();
    format!(
        "{document}---\n{}",
        yaml::render(&yaml::Value::Map(vec![(
            "references".to_owned(),
            yaml::Value::List(read)
        )]))
    )
}
