// SPDX-License-Identifier: MPL-2.0

//! Start here for every read served over a socket. The record, its class,
//! the writer's current claim, the field masks and both ends of each link
//! must all describe one instant. Take the lock once, before choosing any
//! of them. The transport receives only what that reader can see.
mod catalog;
pub(crate) mod recall;
mod search;
pub(crate) use search::SearchCache;
mod evidence;
mod navigation;
mod outcome;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::completed_inspection;
mod watch;
use super::{Grant, Node, Service, authority};
use crate::{
    Collection, Condition, Key, Record, State, Writer, configuration::Bindings,
    sensitive::Sensitive, writer::Endpoint,
};
pub(super) use evidence::Evidence;
use protocol::disclosure::Disclosure;
use std::sync::Arc;
pub(crate) use watch::Subscription;

pub(super) struct Reader<'a> {
    pub(super) node: &'a Node,
    pub(super) writers: &'a Arc<Endpoint>,
    pub(super) configuration: Bindings,
    pub(super) state: &'a State,
    grant: Option<&'a Grant>,
    current: bool,
    masks: Arc<Sensitive>,
    // A detached catalog uses the claims of this reader at capture time.
    // All live reads resolve the writer against the session directory.
    pub(super) claimed: Option<&'a std::collections::BTreeSet<Collection>>,
}

impl Service {
    pub(super) fn reader<'a>(
        &'a self,
        state: &'a mut State,
        grant: Option<&'a Grant>,
    ) -> Reader<'a> {
        let configuration = self.store.configuration();
        Reader {
            current: grant.is_none_or(|held| held.evidence.current(state)),
            masks: state.masks(configuration),
            state,
            claimed: None,
            node: &self.node,
            writers: &self.writers,
            configuration,
            grant,
        }
    }
}

impl Reader<'_> {
    fn class(&self, namespace: &str, ty: &str) -> pki::Class {
        self.state.read_class(&Collection::new(namespace, ty))
    }

    // Decode the Linux projection once. A graph and its description
    // have the same subject as the underlying measurement. A namespace
    // keeps every segment, even one that looks like a graph suffix.
    fn access(&self, namespace: &str, ty: &str) -> Disclosure {
        use protocol::disclosure::{Reader as Grants, Subject};
        let Some(held) = self.grant else {
            return Disclosure::new(true, true, true);
        };
        let resolve = |target: &str| Grants {
            current: self.current,
            owns: self.owned(held.who, namespace, target),
            primary: &held.permissions,
            limits: &held.limits,
        };
        let schema = ty.strip_suffix(".schema");
        if schema == Some(namespace) {
            return resolve(ty).access(Subject::Namespace(namespace));
        }
        let name = crate::series::read_as(schema.unwrap_or(ty));
        let behavior = self.class(namespace, &name).behavior();
        resolve(&name).access(if schema.is_some() {
            Subject::Schema(&name, behavior)
        } else {
            Subject::Value(&name, behavior)
        })
    }

    pub(super) fn permits(&self, collection: &Collection) -> bool {
        self.access(collection.namespace(), &collection.r#type)
            .inspects()
    }

    // A caller has to ask explicitly on a live writer session. A delegate
    // cannot borrow the service's own exception to the ordinary mask.
    fn reveal(&self, writer: Writer, record: &Record) -> bool {
        self.grant.is_none_or(|held| held.limits.is_empty())
            && self.state.writers.active(writer)
            && crate::sensitive::owners(self.configuration, record)
                .iter()
                .any(|namespace| {
                    self.state
                        .claims
                        .iter()
                        .any(|(c, owner)| *owner == writer && c.namespace() == namespace)
                })
    }

    pub(super) fn record(&self, record: &Record, explicit: Option<Writer>) -> Option<Record> {
        self.project(record, explicit, || {})
    }

    fn project(
        &self,
        record: &Record,
        explicit: Option<Writer>,
        consults_target: impl Fn(),
    ) -> Option<Record> {
        let access = self.access(record.key.namespace(), &record.key.r#type);
        if !access.inspects() || self.state.secrets.contains(&record.key.collection()) {
            return None;
        }
        let reveal = explicit.is_some_and(|writer| self.reveal(writer, record));
        let shown = if access.field(true, reveal) {
            record.clone()
        } else {
            self.masks.mask(record.clone())
        };
        Some(if self.grant.is_none() {
            shown
        } else {
            filter_links(self.state, shown, |target| {
                consults_target();
                access.link(self.permits(&target.collection()), true)
            })
        })
    }

    fn condition(&self, report: &Condition) -> Option<Condition> {
        let ns = &report.namespace;
        let access = self.access(ns, &authority::conditions(ns));
        access.inspects().then(|| {
            unsourced_condition(report.clone(), |target| {
                access.link(self.permits(&target.collection()), true)
            })
        })
    }

    pub(super) fn conditions(&self, ns: Option<&str>) -> Vec<Condition> {
        self.state
            .records
            .judgments()
            .filter(|item| ns.is_none_or(|wanted| item.namespace == wanted))
            .filter_map(|item| self.condition(item))
            .collect()
    }

    pub(super) fn list(&self, collection: &Collection, explicit: Option<Writer>) -> Vec<Record> {
        if !self.permits(collection) {
            return Vec::new();
        }
        let secret = self.state.secrets.contains(collection);
        self.state
            .records
            .values()
            .filter(|r| r.key.is_in(collection))
            .filter_map(|r| {
                if secret {
                    // Only an authorized fetcher can list waiting addresses.
                    let mut waiting = r.clone();
                    waiting.spec.clear();
                    Some(waiting)
                } else {
                    self.record(r, explicit)
                }
            })
            .collect()
    }

    // Select by the same schemas the reader could discover in a full
    // opening. Reject unrelated keys before copying or parsing any body.
    pub(super) fn marked_snapshot(&self) -> Vec<Record> {
        self.snapshot(|schema| {
            let k = &schema.key;
            let observation =
                crate::telemetry::discover(k.namespace(), &k.r#type, &k.id, &schema.spec)?;
            Some((
                Collection::new(k.namespace(), observation.ty),
                observation.marked,
            ))
        })
    }

    pub(super) fn persisted_snapshot(&self) -> Vec<Record> {
        self.snapshot(|schema| {
            let key = &schema.key;
            let ty = key.r#type.strip_suffix(".schema")?;
            let fields = crate::Read::of(&schema.spec);
            (fields.get("persist") == Some("yes") && fields.get("class") == Some("state"))
                .then(|| (Collection::new(key.namespace(), ty), true))
        })
    }

    // A selected declaration can be useful even if no body follows it.
    fn snapshot(&self, select: impl Fn(&Record) -> Option<(Collection, bool)>) -> Vec<Record> {
        let mut selected = std::collections::BTreeSet::new();
        let mut rows = Vec::new();
        for raw in self
            .state
            .records
            .values()
            .filter(|r| r.key.r#type.ends_with(".schema"))
        {
            let Some(schema) = self.record(raw, None) else {
                continue;
            };
            if let Some((collection, bodies)) = select(&schema) {
                if bodies {
                    selected.insert(collection);
                }
                rows.push(schema);
            }
        }
        rows.extend(
            self.state
                .records
                .values()
                .filter(|r| selected.contains(&r.key.collection()))
                .filter_map(|r| self.record(r, None)),
        );
        rows.sort_unstable_by(|a, b| a.key.cmp(&b.key));
        rows
    }
}

/// `record` without each link to what the reader can't read, as its
/// type's schema marks them (`source` among them): to that reader, the chain
/// ends there, and nothing names what it can't see. A field whose one
/// value is hidden goes; a list loses the items hidden. An intent, config
/// or one with a lifetime, is served as it was applied, signed text a
/// person reads and may apply again: a reader allowed its kind reads every
/// name in it.
fn filter_links(
    state: &State,
    mut record: crate::Record,
    reads: impl Fn(&crate::Key) -> bool,
) -> crate::Record {
    let Some(shape) = link_shape(state, &record.key.collection()) else {
        return record;
    };
    let mut read = crate::Read::of(&record.spec);
    if crate::links::hide(&shape, &mut read.values, &|address| {
        !readable(address, &reads)
    }) {
        record.spec = crate::door::read(read).to_bytes();
    }
    record
}

fn link_shape(state: &State, collection: &Collection) -> Option<yaml::Value> {
    match state.read_class(collection) {
        pki::Class::Config | pki::Class::Intent => None,
        _ => Some(state.shape(collection)),
    }
}

/// Whether a reader that reads what `reads` allows reads `address`'s
/// target: a record's type, or a namespace's conditions.
fn readable(address: &crate::links::Address, reads: &impl Fn(&crate::Key) -> bool) -> bool {
    use crate::links::Address;
    match address {
        Address::Record { key, .. } => reads(key),
        Address::Every(collection) => reads(&collection.clone().instance("")),
        Address::Condition { namespace, .. } => reads(&crate::Key::new(
            namespace,
            &authority::conditions(namespace),
            "",
        )),
    }
}

/// `condition` without each item of its source the reader can't read.
pub(super) fn unsourced_condition(
    mut condition: crate::Condition,
    reads: impl Fn(&crate::Key) -> bool,
) -> crate::Condition {
    condition
        .source
        .retain(|item| crate::links::any(item).is_none_or(|address| readable(&address, &reads)));
    condition
}

// These probes exercise the same in-lock decisions directly in policy tests.
#[cfg(test)]
impl Service {
    pub(super) fn class(&self, ns: &str, ty: &str) -> pki::Class {
        self.reader(&mut self.store.state(), None).class(ns, ty)
    }
    pub(super) fn owned(&self, who: Option<u32>, ns: &str, ty: &str) -> bool {
        self.reader(&mut self.store.state(), None)
            .owned(who, ns, ty)
    }
    pub(super) fn reads(&self, held: &Grant, ns: &str, ty: &str) -> bool {
        self.reader(&mut self.store.state(), Some(held))
            .access(ns, ty)
            .inspects()
    }
    pub(super) fn sees(&self, held: &Grant, ns: &str, ty: &str) -> bool {
        self.reader(&mut self.store.state(), Some(held))
            .access(ns, ty)
            .visible()
    }
}

#[cfg(test)]
pub(super) fn unsourced(
    store: &crate::Store,
    record: Record,
    reads: impl Fn(&Key) -> bool,
) -> Record {
    filter_links(&store.state(), record, reads)
}

impl Service {
    // Keep authorization, schema interpretation and data selection within
    // one read. Audit a refusal only after releasing the store lock.
    pub(super) fn read_one(
        &self,
        held: Option<&Grant>,
        asker: &str,
        key: Key,
        explicit: Option<Writer>,
    ) -> Result<Option<Record>, tonic::Status> {
        let mut state = self.store.state();
        if !self.reader(&mut state, held).permits(&key.collection()) {
            drop(state);
            if let Some(grant) = held {
                crate::audit::refused(&self.store, asker, &key.r#type, 'r', grant);
            }
            return Ok(None);
        }
        if state.secrets.contains(&key.collection()) {
            return Err(super::refusal(crate::Error::Secret(key)));
        }
        let series = state.series_of(&key);
        let reader = self.reader(&mut state, held);
        let record = match &series {
            Some(found) => found.as_ref(),
            None => reader.state.records.get(&key),
        };
        Ok(record.and_then(|r| reader.record(r, explicit)))
    }

    pub(super) fn read_list(
        &self,
        held: Option<&Grant>,
        asker: &str,
        collection: &Collection,
        explicit: Option<Writer>,
    ) -> Result<Vec<Record>, tonic::Status> {
        let mut state = self.store.state();
        let reader = self.reader(&mut state, held);
        if !collection.r#type.is_empty() && !reader.permits(collection) {
            drop(state);
            if let Some(grant) = held {
                crate::audit::refused(&self.store, asker, &collection.r#type, 'r', grant);
            }
            return Ok(Vec::new());
        }
        if explicit.is_some() && reader.state.secrets.contains(collection) {
            return Err(super::denied("a secret is fetched, not listed".to_owned()));
        }
        Ok(reader.list(collection, explicit))
    }
}
