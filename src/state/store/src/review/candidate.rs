// SPDX-License-Identifier: MPL-2.0

//! A review has exactly one source for the question an owner sees and
//! the record that can take effect. Neither accepts a second body.

use super::*;
use crate::configuration::{self, Change, Reference, Setting};

/// Only a settings batch can include more than one candidate. Clearing a
/// namespace always stands alone and requires its own owner's approval.
pub(super) enum Candidate {
    Setting {
        key: Key,
        spec: yaml::Value,
        references: Vec<Reference>,
    },
    Clear(String),
}

impl Candidate {
    fn setting(setting: Setting) -> Result<Self> {
        let Setting {
            r#type,
            spec,
            references,
        } = setting;
        let (namespace, _) = protocol::names::split(&r#type);
        configuration::document_name(namespace, &r#type)
            .ok_or_else(|| Error::Denied(format!("{type} is not a document type")))?;
        let name = configuration::setting_name(&spec).map_err(Error::Denied)?;
        if let yaml::Value::Map(fields) = &spec
            && let Some(field) = crate::door::repeated(fields, "spec")
        {
            return Err(Error::Denied(format!("{field} is given twice")));
        }
        let key = Key::new(
            namespace,
            &r#type,
            name.as_deref().unwrap_or(configuration::ONLY),
        );
        Ok(Self::Setting {
            key,
            spec,
            references,
        })
    }

    pub(super) fn namespace(&self) -> &str {
        match self {
            Self::Setting { key, .. } => &key.namespace,
            Self::Clear(namespace) => namespace,
        }
    }

    /// References are evidence for a decision. The owner may judge the
    /// expression using that evidence without gaining access to its source.
    pub(super) fn question(&self) -> Written {
        crate::door::text(match self {
            Self::Setting {
                key,
                spec,
                references,
            } => {
                let document = configuration::record_document(&key.r#type, spec.clone());
                configuration::proposal(&document, references)
            }
            Self::Clear(namespace) => configuration::emptied(namespace),
        })
    }

    /// Emit the original fields, including expressions. A clear leaves no
    /// records in the approved namespace's replacement set.
    pub(super) fn document(self) -> Option<(Key, Vec<u8>)> {
        match self {
            Self::Setting { key, spec, .. } => Some((key, yaml::render(&spec).into_bytes())),
            Self::Clear(_) => None,
        }
    }
}

/// Assign positions within each namespace. An owner can tell when it has
/// seen every document it needs to judge without learning another owner's
/// contribution to the same application.
pub(super) fn prepare(store: &Store, number: u64, change: Change) -> Result<Vec<(Key, Candidate)>> {
    let candidates = match change {
        Change::Settings(settings) => settings
            .into_iter()
            .map(Candidate::setting)
            .collect::<Result<Vec<_>>>()?,
        Change::Clear(namespace) => {
            if !protocol::names::is_namespace(&namespace) {
                return Err(Error::Denied("a clear needs one namespace".into()));
            }
            vec![Candidate::Clear(namespace)]
        }
    };
    let mut counts = BTreeMap::new();
    for candidate in &candidates {
        *counts
            .entry(candidate.namespace().to_owned())
            .or_insert(0usize) += 1;
    }
    let mut positions = BTreeMap::new();
    let mut prepared = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let ns = candidate.namespace();
        let position = positions.entry(ns.to_owned()).or_insert(0usize);
        let id = format!("{number}.{position}.{}", counts[ns]);
        *position += 1;
        let key = Key::new(ns, &store.configuration().address(ns, Role::Proposal), &id);
        prepared.push((key, candidate));
    }
    Ok(prepared)
}
