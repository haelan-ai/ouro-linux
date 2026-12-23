// SPDX-License-Identifier: MPL-2.0

//! Config: documents, and how they become the node's desired state.
//!
//! Desired state changes only through config. A document is a record,
//! one to one: `api.namespace` is its namespace, `<namespace>.<kind>.<version>`
//! its type, `spec.name` its ID (or, for a kind a node has only one of,
//! `default`), and `spec` its spec. The plugin that owns
//! the namespace judges proposals. The intake alone writes config.
//!
//! A client applies documents; the intake routes each to its namespace's
//! owner as a proposal, and waits for the owner's verdict. If every verdict
//! accepts, the intake writes every affected namespace in one step,
//! merging the documents into the applied config. If any rejects,
//! nothing changes, and the client gets the reasons. The applied config
//! can be read back as one multi-document text, rendered from the
//! records.
//!
//! A signed judge grant authorizes a program to decide configuration for
//! one namespace. The judge claims its verdict output and config types.
//!
//! An apply edited from one namespace's config, with no documents left,
//! empties that namespace: the intake proposes [`emptied`] for it, and its
//! owner judges the empty config against its rules like any other.

mod document;
pub mod duration;
pub mod edit;
pub mod expression;
pub mod foundation;
pub mod handoff;
pub mod intake;
pub mod observation;
pub mod owner;
pub mod persistence;
pub mod prerequisite;
pub mod saved;
pub mod schema;
pub use ::yaml;

pub use document::{Document, ONLY, parse, record_api, record_document};

/// `new`, made to set its namespaces in full: after its documents, a
/// deletion of each document of `current`, the applied config as read,
/// in one of those namespaces that `new` leaves out. What `ouro apply
/// --replace`, an edit of a whole namespace and a revert send, since an
/// apply on its own changes only the documents it holds.
pub fn replacing(current: &str, new: &str) -> Result<String, String> {
    let new_documents = parse(new)?;
    let namespaces: std::collections::BTreeSet<&str> =
        new_documents.iter().map(|d| d.namespace.as_str()).collect();
    let kept: std::collections::BTreeSet<String> = new_documents.iter().map(Document::id).collect();
    let mut text = new.trim_end().to_owned();
    for document in parse(current)? {
        if namespaces.contains(document.namespace.as_str()) && !kept.contains(&document.id()) {
            let deletion = Document::deletion(&document.id())?;
            if !text.is_empty() {
                text.push_str("\n---\n");
            }
            text.push_str(deletion.to_string().trim_end());
        }
    }
    text.push('\n');
    Ok(text)
}

pub use store::configuration::{Reference, emptied, proposal};

/// What a proposal holds, read from its text: its document, or the
/// namespace it empties ([`emptied`]), and what its expressions read.
#[derive(Debug, PartialEq)]
pub struct Proposed {
    pub document: Option<Document>,
    pub emptied: Option<String>,
    pub references: Vec<Reference>,
}

/// `text` as [`proposal`] or [`emptied`] wrote it, or why it isn't one.
pub fn proposed(text: &str) -> Result<Proposed, String> {
    let mut proposed = Proposed {
        document: None,
        emptied: None,
        references: Vec::new(),
    };
    let field = |value: &yaml::Value, key: &str| {
        value
            .get(key)
            .and_then(yaml::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    for (line, value) in yaml::parse(text)? {
        if let Some(yaml::Value::List(read)) = value.get("references") {
            proposed.references = read
                .iter()
                .map(|reference| Reference {
                    r#type: field(reference, "type"),
                    id: field(reference, "id"),
                    field: field(reference, "field"),
                    value: field(reference, "value"),
                })
                .collect();
        } else if let Some(namespace) = value.get("emptied").and_then(yaml::Value::as_str) {
            proposed.emptied = Some(namespace.to_owned());
        } else if proposed.document.is_none() {
            proposed.document = Some(
                document::document(value)
                    .map_err(|why| format!("the document at line {line}: {why}"))?,
            );
        } else {
            return Err("a proposal holds one document".to_owned());
        }
    }
    Ok(proposed)
}

/// Where proposals and active documents live.
pub const NAMESPACE: &str = "config";
pub use store::configuration::{
    APPLIED, accepted_type, expanded_type, proposal_type, rule_state_type, rule_type, verdict_type,
};
/// The saved copy of the config: where it is, its generation, and whether
/// it was loaded at boot. Written by `configd`.
pub const SAVED: &str = "config.Saved.v1.state";
/// What `config.Saved.v1.state`'s `why=` says while no state
/// partition is open: then the history keeps nothing to put back, and a
/// program waiting for it to has nothing to wait for.
pub const NO_PARTITION: &str = "no state partition is open";
/// The installer found a state partition with no saved config.
pub const EMPTY: &str = "the state partition holds no saved config";

/// An expanded document, described.
pub const EXPANDED: schema::Described = schema::Described::new(
    store::configuration::Role::Expanded.pattern(),
    "a document with expressions, expanded with what the store holds now: what its owner acts on; its text is the document, not fields",
    &[],
);

/// A proposal, described.
pub const PROPOSAL: schema::Described = schema::Described::new(
    store::configuration::Role::Proposal.pattern(),
    "a document waiting for its owner's verdict, with the values its expressions read; its text is the document, not fields",
    &[],
);
/// What follows a config type for its schema, as `.state` follows it for
/// its observed state: `network.Link.v1.configuration.schema`. Its one record has the
/// ID [`ONLY`].
pub const SCHEMA: &str = "schema";

/// The config namespace, described.
pub const NAMESPACE_DESCRIBED: schema::Namespace = schema::Namespace::new(
    NAMESPACE,
    "the node's config as applied and saved, and its applies and envelopes",
);

/// Whether the config in force is saved.
pub const SAVED_CONDITION: schema::Condition = schema::Condition::new(
    "saved",
    "the config in force is saved on the state partition, so it comes back after a reboot",
);

/// Whether every document with expressions expands.
pub const EXPANDED_CONDITION: schema::Condition = schema::Condition::new(
    "expanded",
    "every document with expressions expands with what the store holds now; the reason names any held or stuck",
);

#[cfg(test)]
mod references;
#[cfg(test)]
mod tests;
