// SPDX-License-Identifier: MPL-2.0

//! An owner's verdicts, without a store: the owner's own
//! `config::owner::Owner`, reading observed state from a [`World`].

use std::collections::BTreeMap;

use config::{
    Document, expression,
    owner::{Live, Owner, Verdict},
};

use crate::world::World;

/// An owner, and the `validate` its plugin runs it with.
pub struct Judge {
    pub owner: Owner,
    pub validate: fn(&Document) -> Result<(), String>,
}

/// What the store keeps between changes for live values: each document's
/// form as the `expand` plugin last expanded it, which it keeps when a
/// document stops expanding, and as its owner last accepted it.
#[derive(Default)]
pub struct Memory {
    pub expanded: BTreeMap<String, Document>,
    pub accepted: BTreeMap<String, Document>,
}

impl Judge {
    /// Each document's verdict, if `documents` were applied as the
    /// namespace's whole config.
    pub fn verdicts(&self, documents: &[Document], world: &World) -> Vec<Verdict> {
        self.owner.verdicts(
            documents,
            &mut |t: &str, id: &str| world.spec(t, id),
            self.validate,
        )
    }

    /// Whether `documents`, as the namespace's whole config after an apply,
    /// are accepted: those the plugin would act on now, expanded, or the
    /// first reason one is refused, with its ID.
    pub fn judge(&self, documents: &[Document], world: &World) -> Result<Vec<Document>, String> {
        let mut acting = Vec::new();
        for (verdict, document) in self.verdicts(documents, world).into_iter().zip(documents) {
            match verdict {
                Verdict::Accept(expanded) => acting.push(expanded),
                Verdict::Hold(_) => {}
                Verdict::Reject(why) => return Err(format!("{}: {why}", document.id())),
            }
        }
        Ok(acting)
    }

    /// What the plugin acts on with `world` as it is now, as
    /// `Owner::documents` gives it, keeping `memory` as the store would.
    pub fn live(&self, documents: &[Document], world: &World, memory: &mut Memory) -> Live {
        for document in documents {
            if !expression::has_expressions(&document.spec) {
                continue;
            }
            if let Ok(expanded) = expression::expand_with(
                document,
                |ty| world.records.keys().any(|(name, _)| name == ty),
                &mut |r| world.lookup(r),
            ) {
                memory.expanded.insert(document.id(), expanded);
            }
        }
        let (expanded, accepted) = (&memory.expanded, &memory.accepted);
        let live = self.owner.live(
            documents,
            &mut |d: &Document| expanded.get(&d.id()).cloned(),
            &mut |d: &Document| accepted.get(&d.id()).cloned(),
            &mut |t: &str, id: &str| world.spec(t, id),
            self.validate,
        );
        for document in &live.documents {
            memory.accepted.insert(document.id(), document.clone());
        }
        live
    }
}

/// The config as configd saves it: each document as its owner writes it,
/// a record, read back the way `Client::config` renders the config in
/// force.
pub fn saved(documents: &[Document]) -> String {
    documents
        .iter()
        .filter_map(|document| {
            let spec = document.spec_text();
            Document::from_record(&document.namespace, &document.r#type(), spec.as_bytes())
        })
        .map(|document| document.to_string())
        .collect::<Vec<_>>()
        .join("---\n")
}
