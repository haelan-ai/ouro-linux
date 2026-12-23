// SPDX-License-Identifier: MPL-2.0

//! Both directions name the same link. Only the disclosed snapshot can
//! populate this index. Nothing inspects a raw record or parses its text.
use super::{Link, Relation};
use crate::{Address, Value, View};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Index {
    links: Vec<Link>,
    from: BTreeMap<Address, Vec<usize>>,
    to: BTreeMap<Address, Vec<usize>>,
}

impl Index {
    pub(super) fn new(view: &View) -> Self {
        let mut index = Self::default();
        for reading in view.records() {
            let source = reading.address();
            for (name, value) in reading.fields() {
                let mut add = |target: &Address, relation| {
                    // A view narrowed with below() may still mention a
                    // visible reference outside the selected subtree.
                    if view.get(target).is_none() {
                        return;
                    }
                    let position = index.links.len();
                    index.from.entry(source.clone()).or_default().push(position);
                    index.to.entry(target.clone()).or_default().push(position);
                    index.links.push(Link {
                        source: source.clone(),
                        field: name.clone(),
                        relation,
                        target: target.clone(),
                    });
                };
                match value {
                    Value::Members(members) => {
                        for target in members {
                            add(target, Relation::Member);
                        }
                    }
                    Value::References(references) => {
                        for (label, target) in references {
                            add(target, Relation::Reference(label.clone()));
                        }
                    }
                    _ => {}
                }
            }
        }
        index
    }

    pub(super) fn outgoing(&self, key: &Address) -> impl Iterator<Item = &Link> + use<'_> {
        self.from
            .get(key)
            .into_iter()
            .flatten()
            .map(|&i| &self.links[i])
    }

    pub(super) fn incoming(&self, key: &Address) -> impl Iterator<Item = &Link> + use<'_> {
        self.to
            .get(key)
            .into_iter()
            .flatten()
            .map(|&i| &self.links[i])
    }
}
