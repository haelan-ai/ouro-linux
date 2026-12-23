// SPDX-License-Identifier: MPL-2.0

//! The practice mark: `node.Practice.v1.configuration`, the node's one config kind, a
//! document an owner applies to say this node is for practice, so drills
//! may break things on it on purpose. The node program owns the kind and
//! does nothing with it: it judges each document against the schema and
//! takes nothing else from it.
//!
//! ```yaml
//! api:
//!   namespace: node
//!   kind: Practice
//!   version: v1
//!   facet: configuration
//! spec:
//!   drills: true
//! ```
//!
//! The mark is there only while the document is, with `drills: true`.

use std::error::Error;

use config::{
    owner::Owner,
    schema::{Field, Kind, Shape},
};
use controller::Controller;
use store::{Collection, client::Client};

use crate::NODE;

/// The kind's spec.
const SPEC: Shape = Shape::Map(&[Field {
    name: "drills",
    shape: Shape::Bool,
    required: true,
    description: "whether drills may run on this node, each breaking one thing on purpose for a person to find",
}]);

/// The owner of the node namespace's config: this one kind.
fn owner() -> Owner {
    Owner::new(
        &NODE,
        &[const {
            Kind::new(
                "node.Practice.v1.configuration",
                "whether this node is for practice: its owner's word that drills may run on it",
                &SPEC,
            )
        }],
    )
}

pub(crate) struct Practice;

impl Controller for Practice {
    fn name(&self) -> &str {
        "node"
    }

    fn inputs(&self) -> Vec<Collection> {
        owner().inputs()
    }

    fn intents(&self) -> Vec<(Collection, String)> {
        owner().intents()
    }

    fn described(&self) -> Vec<(Collection, String)> {
        owner().described()
    }

    /// Gives a verdict on each proposal, from the schema alone.
    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        owner().run(store, |_| Ok(()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn practice_kind_claims_with_its_schema() {
        let store = store::Store::new();
        let w = store.writer();
        let intents = owner().intents();
        assert_eq!(intents.len(), 1);
        for (collection, schema) in intents {
            store
                .claim_intent(w, std::slice::from_ref(&collection), None, &schema)
                .unwrap();
            let key = store::Key::new(
                collection.namespace(),
                &format!("{}.schema", collection.r#type),
                config::ONLY,
            );
            let published = String::from_utf8(
                store
                    .get(&key)
                    .expect("schema present right after claim")
                    .spec,
            )
            .unwrap();
            assert_eq!(published, format!("class: intent\n{schema}"));
            store::described::published(&published).unwrap();
        }
    }
}
