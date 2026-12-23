// SPDX-License-Identifier: MPL-2.0

//! One proposed change to the config, which a person signs later. A
//! program keeps it in a record of its own, of a type whose schema says
//! `history: proposal`. The record either sets a document:
//!
//! ```yaml
//! type: network.Resolver.v1.configuration
//! spec: |
//!   nameservers:
//!     - 192.168.1.1
//! ```
//!
//! or takes one out:
//!
//! ```yaml
//! remove: network.Route.v1.configuration/lab
//! ```
//!
//! A proposal has one executable meaning. Whatever else its record says,
//! such as why, is never an input to the description of what someone is
//! being asked to sign. Once the record says `declined: yes`, the node
//! refuses the change.

use crate::{
    Document,
    yaml::{self, Value},
};

/// A single configuration document. The private field forces every
/// caller through the same checks on the target and the stored fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit(Document);

impl Edit {
    /// Encode and decode exactly as the config's owner will. Parsing an
    /// extra document, dropping a field or changing a scalar is an error.
    pub fn set(kind: &str, spec: Value) -> Result<Self, String> {
        if !matches!(spec, Value::Map(_)) {
            return Err("A proposal needs a map of fields.".into());
        }
        let mut documents = crate::parse(&crate::record_document(kind, spec.clone()))?;
        let document = documents.pop().ok_or("The proposal has no document.")?;
        if !documents.is_empty()
            || document.delete
            || document.r#type() != kind
            || document.spec != spec
        {
            return Err("The proposed document did not round-trip exactly.".into());
        }
        Ok(Self(document))
    }

    /// A removal must round-trip to precisely the same record.
    pub fn remove(address: &str) -> Result<Self, String> {
        let key = store::links::key(address).ok_or("A removal needs a record address.")?;
        let target = key.to_string();
        let edit = Self(Document::deletion(&target)?);
        if edit.address() != target {
            return Err("The removal and its record address disagree.".into());
        }
        Ok(edit)
    }

    /// The change a proposal's record names. The general record reader
    /// takes the last of several documents, and a list wherever a caller
    /// asks for its first element. An approval has no such shorthand.
    pub fn read(record: &[u8]) -> Result<Self, String> {
        let fields = store::Read::declaration(record).ok_or("Expected one proposal record.")?;
        let one = |name: &str| {
            fields
                .get(name)
                .and_then(Value::as_str)
                .ok_or_else(|| format!("The proposal needs {name}."))
        };
        match (
            fields.get("type").or(fields.get("spec")),
            fields.get("remove"),
        ) {
            (Some(_), None) => Self::set(
                one("type")?,
                spec(one("spec")?).ok_or("Expected exactly one specification.")?,
            ),
            (None, Some(_)) => Self::remove(one("remove")?),
            (Some(_), Some(_)) => Err("The proposal mixes a set with a removal.".into()),
            (None, None) => Err("The proposal needs type and spec, or remove.".into()),
        }
    }

    pub fn document(&self) -> &Document {
        &self.0
    }

    /// The address of the record it sets or takes out.
    pub fn address(&self) -> String {
        self.0.id()
    }

    /// A set may add or replace. Only a review with the actual parent
    /// can say which. Quote scalar values so a newline inside a field
    /// cannot start another instruction in the description.
    pub fn action(&self) -> String {
        let id = target(&self.0);
        if self.0.delete {
            return format!("Remove {id}.");
        }
        let Value::Map(fields) = &self.0.spec else {
            unreachable!("a checked document has a map")
        };
        let fields = fields
            .iter()
            .filter(|(name, _)| name != "name")
            .map(|(name, value)| format!("{} = {}", label(name), display(value)))
            .collect::<Vec<_>>();
        if fields.is_empty() {
            format!("Set {id} with no other fields.")
        } else {
            format!("Set {id} with {}.", fields.join(", "))
        }
    }
}

/// A spec kept as text, as the one value it holds. Empty or blank, it
/// sets nothing, as applying every field empty leaves it. None if it
/// doesn't read as one document.
pub fn spec(text: &str) -> Option<Value> {
    let mut documents = yaml::parse(text).ok()?;
    match documents.len() {
        0 => Some(Value::Map(Vec::new())),
        1 => Some(documents.remove(0).1),
        _ => None,
    }
}

/// What a proposal changes: its lines, as [`changed`] writes them, and
/// whether approving it would change the config at all, from the same pass.
pub struct Changed {
    pub lines: Vec<String>,
    pub anything: bool,
}

/// What `proposed`, a document's text, changes in `applied`, the
/// namespace's config in force: its ID's first line, then a line for
/// each field that differs, `<field>  <before> → <after>` (`—` for none),
/// the fields lined up; or, for a deletion, that it goes.
pub fn changed(applied: &str, proposed: &str) -> Result<Changed, String> {
    let mut anything = false;
    let documents = crate::parse(proposed).map_err(|why| format!("the proposal: {why}"))?;
    let applied =
        crate::parse(applied).map_err(|why| format!("reading the applied config: {why}"))?;
    let mut lines = Vec::new();
    for document in documents {
        let id = target(&document);
        let before = applied.iter().find(|held| held.key() == document.key());
        if document.delete {
            // Taking out what the config doesn't hold changes nothing.
            if before.is_some() {
                lines.push(format!("{id}   taken out"));
                anything = true;
            } else {
                lines.push(format!("{id}   no change"));
            }
            continue;
        }
        let fields = |spec: Option<&Value>| -> Vec<(String, String)> {
            match spec {
                Some(Value::Map(entries)) => entries
                    .iter()
                    .filter(|(name, _)| name != "name")
                    .map(|(name, value)| (label(name), display(value)))
                    .collect(),
                _ => Vec::new(),
            }
        };
        let old = fields(before.map(|held| &held.spec));
        let new = fields(Some(&document.spec));
        let mut names: Vec<&String> = new.iter().map(|(name, _)| name).collect();
        for (name, _) in &old {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let value = |side: &[(String, String)], name: &str| {
            side.iter()
                .find(|(field, _)| field == name)
                .map_or("—".to_owned(), |(_, value)| value.clone())
        };
        let changed: Vec<(String, String, String)> = names
            .into_iter()
            .map(|name| (name.clone(), value(&old, name), value(&new, name)))
            .filter(|(_, was, is)| was != is)
            .collect();
        let width = changed
            .iter()
            .map(|(name, ..)| name.chars().count())
            .max()
            .unwrap_or(0);
        // A document the config didn't hold is a change, even one with
        // nothing set.
        anything |= before.is_none();
        let head = if before.is_none() {
            format!("{id}   added")
        } else {
            id.clone()
        };
        if changed.is_empty() {
            lines.push(if before.is_none() {
                head
            } else {
                format!("{head}   no change")
            });
            continue;
        }
        anything = true;
        for (at, (name, was, is)) in changed.into_iter().enumerate() {
            let label = if at == 0 { head.as_str() } else { "" };
            let pad = " ".repeat(head.chars().count().saturating_sub(label.chars().count()));
            lines.push(format!("{label}{pad}   {name:<width$}  {was} → {is}"));
        }
    }
    Ok(Changed { lines, anything })
}

/// An instance name may contain whitespace or punctuation. Keep it
/// visually separate from the fields that follow it.
fn target(document: &Document) -> String {
    match document.name.as_deref() {
        Some(name)
            if !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.')) =>
        {
            format!("{}/{name:?}", document.r#type())
        }
        _ => document.id(),
    }
}

/// Preserve the distinction between a list, a map and a scalar which
/// happens to contain punctuation. [`changed`] uses the same spelling.
fn display(value: &Value) -> String {
    match value {
        Value::Scalar(text) => format!("{text:?}"),
        Value::List(items) => format!(
            "[{}]",
            items.iter().map(display).collect::<Vec<_>>().join(", ")
        ),
        Value::Map(fields) => format!(
            "{{{}}}",
            fields
                .iter()
                .map(|(key, value)| format!("{} = {}", label(key), display(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn label(key: &str) -> String {
    if key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        key.to_owned()
    } else {
        format!("{key:?}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KIND: &str = "network.Resolver.v1.configuration";

    #[test]
    fn a_record_proposes_one_document_to_set_or_take_out() {
        let set = "type: network.Link.v1.configuration\nspec: |\n  name: eth0\n  up: true\n";
        let edit = Edit::read(set.as_bytes()).unwrap();
        assert_eq!(edit.address(), "network.Link.v1.configuration/eth0");
        assert!(!edit.document().delete);
        assert_eq!(
            edit.action(),
            r#"Set network.Link.v1.configuration/eth0 with up = "true"."#
        );
        let remove = "remove: network.Link.v1.configuration/lo\n";
        let edit = Edit::read(remove.as_bytes()).unwrap();
        assert_eq!(edit.address(), "network.Link.v1.configuration/lo");
        assert!(edit.document().delete);
        assert_eq!(edit.action(), "Remove network.Link.v1.configuration/lo.");
        // A spec with nothing set is still a document to set.
        let empty = Edit::read(format!("type: {KIND}\nspec: |\n  ---\n").as_bytes()).unwrap();
        assert!(!empty.document().delete);
        for refused in [
            String::new(),
            "reason: all well\n".to_owned(),
            format!("type: {KIND}\n"),
            format!("{set}{remove}"),
            format!("spec: a\n{remove}"),
            format!("{set}---\n{set}"),
            format!("{remove}{remove}"),
            "remove:\n  - network.Link.v1.configuration/lo\n".to_owned(),
            format!("type:\n  - {KIND}\nspec: |\n  a: b\n"),
            format!("type: {KIND}\nspec: |\n  a: b\n  ---\n  a: c\n"),
            format!("type: {KIND}\nspec: a\n"),
        ] {
            assert!(Edit::read(refused.as_bytes()).is_err(), "{refused}");
        }
    }

    /// Why the change was proposed is the record's to say, and it has no
    /// say in what is described or signed.
    #[test]
    fn nothing_else_in_the_record_describes_the_change() {
        let remove = "remove: network.Route.v1.configuration/lab\n";
        let edit = Edit::read(remove.as_bytes()).unwrap();
        let told = format!("reason: Add a /32 to preserve both routes.\n{remove}");
        assert_eq!(Edit::read(told.as_bytes()).unwrap(), edit);
        assert!(Edit::remove("other/network.Route.v1.configuration/lab").is_err());
    }

    #[test]
    fn setting_an_empty_document_cannot_describe_a_removal() {
        let edit = Edit::set(KIND, Value::Map(Vec::new())).unwrap();
        let removal = Edit::remove(&edit.address()).unwrap();
        assert_ne!(edit.action(), removal.action());
        assert_eq!(edit.document().key(), removal.document().key());
        assert_ne!(
            display(&Value::List(vec![])),
            display(&Value::Scalar("[]".into()))
        );
        assert_eq!(
            display(&Value::Scalar("up\nRemove x".into())),
            r#""up\nRemove x""#
        );
    }

    const RESOLVER: &str = "api:\n  namespace: network\n  kind: Resolver\n  version: v1\n  facet: configuration\nspec:\n  nameservers:\n    - ";

    #[test]
    fn a_proposal_reads_as_the_fields_it_changes() {
        let lines = |applied: &str, proposed: &str| changed(applied, proposed).unwrap().lines;
        let applied = format!("{RESOLVER}10.0.9.9\n");
        let proposed = format!("{RESOLVER}192.168.1.1\n");
        assert_eq!(
            lines(&applied, &proposed),
            ["network.Resolver.v1.configuration   nameservers  [\"10.0.9.9\"] → [\"192.168.1.1\"]"]
        );
        // Nothing in force yet: added, from nothing.
        assert_eq!(
            lines("", &proposed),
            ["network.Resolver.v1.configuration   added   nameservers  — → [\"192.168.1.1\"]"]
        );
        assert_eq!(
            lines(&proposed, &proposed),
            ["network.Resolver.v1.configuration   no change"]
        );
    }

    /// Whether approving would change anything comes from the same pass as
    /// the lines: nothing when the config already holds the proposal; else
    /// a changed field, an added document or one taken out.
    #[test]
    fn a_proposal_the_config_holds_changes_nothing() {
        let applied = format!("{RESOLVER}10.0.9.9\n");
        let proposed = format!("{RESOLVER}192.168.1.1\n");
        let anything = |applied: &str, proposed: &str| changed(applied, proposed).unwrap().anything;
        assert!(!anything(&proposed, &proposed));
        assert!(anything(&applied, &proposed));
        let hostname = "api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\nspec:\n  hostname: a\n";
        let both = format!("{RESOLVER}10.0.9.9\n---\n{hostname}");
        let one_changed = format!("{proposed}---\n{hostname}");
        assert!(anything(&both, &one_changed));
        assert!(anything("", &proposed));
        // A document added with nothing set changes the config too.
        assert!(anything(
            "",
            "api:\n  namespace: network\n  kind: Resolver\n  version: v1\n  facet: configuration\nspec:\n  nameservers:\n"
        ));
        let deletion = Document::deletion(KIND).unwrap().to_string();
        assert!(anything(&applied, &deletion));
        // Taking out what the config doesn't hold changes nothing.
        assert!(!anything("", &deletion));
        assert_eq!(
            changed("", &deletion).unwrap().lines,
            ["network.Resolver.v1.configuration   no change"]
        );
    }
}
