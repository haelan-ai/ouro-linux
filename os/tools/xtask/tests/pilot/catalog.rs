// SPDX-License-Identifier: MPL-2.0

//! A host interpretation of the controller's declaration. Only the old
//! collection reaches the store. A presentation never supplies a grant.
use std::{collections::BTreeMap, sync::Arc, time::Duration};

use config::{
    schema::Described,
    yaml::{self, Value},
};
use pki::Class;
use store::{Collection, Key, Store, Writer, names};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Facet {
    Check,
    Action,
    Result,
}

impl Facet {
    pub fn name(self) -> &'static str {
        match self {
            Self::Check => "check",
            Self::Action => "action",
            Self::Result => "result",
        }
    }

    pub fn class(self) -> Class {
        match self {
            Self::Check | Self::Action => Class::Intent,
            Self::Result => Class::State,
        }
    }
}

pub struct Contribution<'a> {
    pub program: &'a plugin::Declaration,
    pub facet: Facet,
    pub kind: &'a str,
    pub schema: String,
    pub lifetime: Duration,
    pub answer: &'a Described,
}

#[derive(Debug)]
pub struct Entry {
    pub facet: Facet,
    pub wire: Collection,
    pub owner: u32,
    pub writer: Writer,
    pub class: Class,
    pub schema: Value,
    pub related: String,
}

impl Entry {
    pub fn subject(&self) -> &str {
        names::family(&self.wire.r#type)
    }
    pub fn address(&self) -> String {
        format!("{}.{}", self.subject(), self.facet.name())
    }
    pub fn key(&self, id: &str) -> Key {
        Key::new(self.wire.namespace(), &self.wire.r#type, id)
    }
    pub fn may(&self, grant: &[String], operation: char) -> bool {
        pki::may(grant, operation, &self.wire.r#type, self.class)
    }
    pub fn visible(&self, grant: &[String]) -> bool {
        self.class.letters().iter().any(|op| self.may(grant, *op))
    }
}

#[derive(Default)]
pub struct Catalog {
    pub store: Arc<Store>,
    entries: BTreeMap<String, Entry>,
}

impl Catalog {
    /// Build privately. A failure drops the whole test store, including
    /// any earlier claims. No partial catalog escapes.
    pub fn checked(items: &[Contribution<'_>]) -> Result<Self, String> {
        let mut catalog = Self::default();
        for item in items {
            let Some((ns, _, _, Some(_))) = names::versioned(item.kind) else {
                return Err("expected one versioned subject".into());
            };
            if !names::is_namespace(ns)
                || !names::is_reach(names::qualified_kind(item.kind))
                || names::kind(item.kind).is_empty()
                || item.facet.class() != Class::Intent
                || item.lifetime.as_secs() == 0
                || item.lifetime.subsec_nanos() != 0
            {
                return Err("invalid request declaration".into());
            }
            let answer = item.answer.r#type();
            if names::namespace(answer) != ns
                || answer == item.kind
                || ["phase", "requester", "reason"]
                    .iter()
                    .any(|f| item.answer.named(f).is_none())
            {
                return Err("answer does not describe this request".into());
            }
            let request = Collection::new(ns, item.kind);
            let reply = Collection::new(ns, answer);
            let owner = item.program.user;
            for ty in [item.kind, answer] {
                if !item.program.types.contains(&(ns.into(), ty.into())) {
                    return Err(format!("undeclared writer for {ty}"));
                }
            }
            // Each controller loop opens a separate writer connection.
            // Its user identifies the program, not the connection.
            let writer = catalog.store.writer();
            catalog
                .store
                .claim_intent(
                    writer,
                    std::slice::from_ref(&request),
                    Some(item.lifetime),
                    &format!("result: {answer}\n{}", item.schema),
                )
                .map_err(|e| e.to_string())?;
            catalog
                .store
                .claim_unmarked_described(
                    writer,
                    std::slice::from_ref(&reply),
                    &item.answer.published(&[], &[]),
                )
                .map_err(|e| e.to_string())?;
            let request_name = format!("{}.{}", names::family(item.kind), item.facet.name());
            let result_name = format!("{}.result", names::family(item.kind));
            for (wire, facet, related) in [
                (request, item.facet, result_name),
                (reply, Facet::Result, request_name),
            ] {
                let key = Key::new(ns, &format!("{}.schema", wire.r#type), "default");
                let record = catalog.store.get(&key).ok_or("no published schema")?;
                let text = String::from_utf8(record.spec).map_err(|e| e.to_string())?;
                store::described::published(&text)?;
                let class = Class::of_schema(&text).ok_or("missing class")?;
                if class != facet.class() || catalog.store.claimant(&wire) != Some(writer) {
                    return Err("the published contract disagrees with its declaration".into());
                }
                let schema = yaml::parse(&text)?.pop().ok_or("empty schema")?.1;
                let entry = Entry {
                    facet,
                    wire,
                    writer,
                    owner,
                    class,
                    schema,
                    related,
                };
                if catalog.entries.insert(entry.address(), entry).is_some() {
                    return Err("ambiguous address".into());
                }
            }
        }
        Ok(catalog)
    }

    pub fn all(&self) -> impl Iterator<Item = &Entry> {
        self.entries.values()
    }
    pub fn resolve(&self, address: &str) -> Option<&Entry> {
        self.entries.get(address)
    }

    /// This is the only input to the human and agent renderers. A delegate
    /// is bounded by both grants. A hidden entry has no position or count.
    pub fn visible<'a>(&'a self, caller: &[String], agent: Option<&[String]>) -> Vec<&'a Entry> {
        self.all()
            .filter(|e| e.visible(caller) && agent.is_none_or(|g| e.visible(g)))
            .collect()
    }
}
