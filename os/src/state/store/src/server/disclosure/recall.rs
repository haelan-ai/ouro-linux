// SPDX-License-Identifier: MPL-2.0

//! One worker per store. Mutations only signal it. Neither the worker nor
//! the reader holds the store lock over inference, ranking or disk I/O.
use super::{Collection, Grant, Key, Record, Service};
use crate::{
    Phase, Read,
    api::{
        inference::EMBEDDING,
        store::{CachePage, CacheRequest, MatchField, Passage, RecallPage, RecallRequest},
    },
    client::{
        Client,
        recall::{Model, selection},
    },
    features::Table,
};
use protocol::{
    client::recall::{self, Embedding, Encoder, Error, Field, Index, Prepared, Ranking},
    history::Hash,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
use tonic::Status;

const MODEL: &str = "inference.Model.v1.configuration";
type Scope = (Collection, String);
#[derive(Clone, PartialEq, Eq)]
struct Assignment {
    source: Key,
    version: u64,
    model: Model,
}
type Plans = BTreeMap<Scope, Assignment>;
type Published = BTreeMap<Scope, (Assignment, Arc<Index>)>;

pub(crate) struct Notice {
    selected: BTreeSet<Collection>,
    tx: mpsc::SyncSender<()>,
}

impl Notice {
    pub(crate) fn changed(&self, key: &Key) {
        if key.r#type == MODEL
            || key.r#type.ends_with(".schema")
            || self.selected.contains(&key.collection())
        {
            let _ = self.tx.try_send(());
        }
    }
}

#[derive(Default)]
struct Shared {
    indexes: Published,
    snapshot: Vec<u8>,
    generation: u64,
    restored: Option<Table>,
    supplied: bool,
}

#[derive(Default)]
pub(crate) struct Recall {
    shared: Mutex<Shared>,
    wake: Mutex<Option<mpsc::SyncSender<()>>>,
    query: Mutex<()>,
}

impl Recall {
    pub(in crate::server) fn exchange(&self, request: CacheRequest) -> Result<CachePage, Status> {
        let restore = request
            .restore
            .as_deref()
            .map(|b| {
                Table::decode(b).ok_or_else(|| Status::invalid_argument("invalid feature cache"))
            })
            .transpose()?;
        let mut held = self.shared.lock().unwrap();
        if let Some(rows) = restore {
            if held.supplied {
                return Err(Status::already_exists("cache already supplied"));
            }
            held.supplied = true;
            held.restored = Some(rows);
            if let Some(tx) = self.wake.lock().unwrap().as_ref() {
                let _ = tx.try_send(());
            }
        }
        let mut page = CachePage {
            generation: held.generation,
            ..Default::default()
        };
        if page.generation != request.known && request.restore.is_none() {
            page.snapshot = held.snapshot.clone();
        }
        Ok(page)
    }
}

struct Scalar {
    key: Key,
    version: u64,
    text: String,
}

impl Scalar {
    fn field<'a>(&'a self, name: &'a str) -> Field<'a> {
        Field {
            key: &self.key,
            field: name,
            version: Some(self.version),
            text: &self.text,
        }
    }
}

fn scalar(row: &Record, name: &str, filters: &[MatchField]) -> Option<Scalar> {
    if row.phase != Phase::Active {
        return None;
    }
    let spec = Read::declaration(&row.spec)?;
    let value = |field: &str| {
        spec.get(field)?
            .as_str()
            .filter(|s| *s != crate::sensitive::MASK)
    };
    for filter in filters {
        if value(&filter.field)? != filter.value {
            return None;
        }
    }
    let text = value(name)?;
    if text.trim().is_empty() {
        return None;
    }
    Some(Scalar {
        key: row.key.clone(),
        version: row.version,
        text: text.to_owned(),
    })
}

fn execute(grant: &Grant) -> bool {
    grant.allows(false, |p| pki::may(p, 'x', EMBEDDING, pki::Class::Intent))
}

fn full() -> Status {
    Status::resource_exhausted("recall collection exceeds capacity")
}

impl Service {
    fn indexer(&self) -> Option<Grant> {
        let (who, _) = self.node.indexing.as_ref()?;
        let permissions = self.node.permissions.as_ref()?.get(who)?.clone();
        let grant = Grant {
            permissions,
            who: Some(*who),
            ..Default::default()
        };
        execute(&grant).then_some(grant)
    }

    fn plans(&self) -> Plans {
        let mut plans = Plans::new();
        let Some(grant) = self.indexer() else {
            return plans;
        };
        let kind = Collection::of(MODEL);
        let Ok(rows) = self.read_list(Some(&grant), "state", &kind, None) else {
            return plans;
        };
        for row in rows.into_iter().filter(|r| r.phase == Phase::Active) {
            let Some(value) = Read::declaration(&row.spec) else {
                continue;
            };
            let Some(yaml::Value::List(fields)) = value.get("index") else {
                continue;
            };
            let Some(hash) = value.get("sha256").and_then(|s| s.as_str()) else {
                continue;
            };
            let Ok(model) = Model::new(&row.key.id, hash) else {
                continue;
            };
            let plan = Assignment {
                source: row.key,
                version: row.version,
                model,
            };
            for field in fields {
                let Some(scope) = field.as_str().and_then(selection) else {
                    return Plans::new();
                };
                if plans.len() >= 32 || plans.insert(scope, plan.clone()).is_some() {
                    return Plans::new();
                }
            }
        }
        plans
    }

    fn disclosed(
        &self,
        grant: Option<&Grant>,
        scope: &Scope,
        filters: &[MatchField],
    ) -> Result<Vec<Scalar>, Status> {
        let (kind, name) = scope;
        let catalog = self.capture_catalog(grant, Some(kind.namespace()), |key| key.is_in(kind));
        catalog.projected(|reader, records, _| {
            let mut budget = 32usize << 20;
            let mut left = 16384_usize;
            let mut rows = Vec::new();
            for record in records {
                if let Some(row) = reader.record(record, None) {
                    left = left.checked_sub(1).ok_or_else(full)?;
                    budget = budget.checked_sub(row.spec.len()).ok_or_else(full)?;
                    if let Some(s) = scalar(&row, name, filters) {
                        rows.push(s);
                    }
                }
            }
            Ok(rows)
        })
    }

    fn encoder(&self) -> Result<Client, Error> {
        let (_, path) = self.node.indexing.as_ref().ok_or(Error::Model)?;
        let mut client = Client::connect_once(path).map_err(|_| Error::Model)?;
        client.set_timeout(Some(Duration::from_secs(30)));
        Ok(client)
    }

    pub(in crate::server) fn recall_page(
        &self,
        grant: Option<Grant>,
        asker: &str,
        request: RecallRequest,
    ) -> Result<RecallPage, Status> {
        let invalid = || Status::invalid_argument("invalid recall request");
        let kind = request.collection.ok_or_else(invalid)?;
        let scope: Scope = (kind.into(), request.field);
        let name = &scope.1;
        if selection(&format!("{}/{}", scope.0.r#type, name)).as_ref() != Some(&scope)
            || !(1..=12).contains(&request.limit)
            || request.text.trim().is_empty()
            || request.text.len() > 4096
            || request.filters.len() > 64
            || request.filters.iter().any(|f| {
                f.field.len() > 4096
                    || f.value.len() > 4096
                    || !protocol::record::names::word(&f.field, false)
            })
        {
            return Err(invalid());
        }
        let mut fields = self.disclosed(grant.as_ref(), &scope, &request.filters)?;
        if fields.is_empty() {
            return Ok(RecallPage::default());
        }
        let mut answer = RecallPage::default();
        let mut semantic = None;
        if grant.as_ref().is_none_or(execute)
            && let Some(plan) = self.plans().remove(&scope)
        {
            let index = self
                .store
                .recall
                .shared
                .lock()
                .unwrap()
                .indexes
                .get(&scope)
                .filter(|(saved, _)| *saved == plan)
                .map(|(_, i)| i.clone());
            let vector = self
                .store
                .recall
                .query
                .try_lock()
                .map_err(|_| Error::Model)
                .and_then(|_one| {
                    self.encoder()
                        .and_then(|mut c| plan.model.bind(&mut c).query(&request.text))
                });
            // Nothing observed before a potentially long encoder call can
            // authorize a passage or influence the new document frequencies.
            fields = self.disclosed(grant.as_ref(), &scope, &request.filters)?;
            if self.plans().get(&scope) == Some(&plan) {
                if let Ok(v) = vector {
                    semantic = Some((
                        index.unwrap_or_else(|| Arc::new(Index::new(Some(plan.model.identity())))),
                        v,
                    ));
                } else {
                    answer.encoder_unavailable = true;
                }
            }
        }
        let candidates = fields.iter().map(|s| s.field(name));
        let limit = request.limit as usize;
        let hits = if let Some((index, v)) = semantic {
            let Ranking { hits, pending } = index
                .rank(candidates, &request.text, limit, Some(v), None)
                .map_err(|_| full())?;
            answer.pending = Some(pending as u32);
            hits
        } else {
            recall::rank(candidates, &request.text, limit).map_err(|_| full())?
        };
        for hit in hits {
            let changed = || Status::aborted("source changed during recall");
            let row = self
                .read_one(grant.as_ref(), asker, hit.key.clone(), None)?
                .ok_or_else(changed)?;
            let source = scalar(&row, name, &request.filters).ok_or_else(changed)?;
            let text = hit
                .excerpt(source.field(name))
                .ok_or_else(changed)?
                .to_string();
            answer.hits.push(Passage {
                key: Some(row.key.into()),
                version: row.version,
                start: hit.start as u64,
                end: hit.end as u64,
                bm25: hit.bm25,
                cosine: hit.cosine,
                score: hit.score,
                text,
            });
        }
        Ok(answer)
    }
}

struct Build<'a> {
    service: &'a Service,
    grant: &'a Grant,
    old: &'a Table,
    next: Table,
    connection: Option<Client>,
    offline: bool,
    failed: BTreeSet<[u8; 32]>,
    retry: bool,
    remaining: usize,
    values: usize,
    saturated: bool,
}

struct Passages<'a, 'b> {
    build: &'a mut Build<'b>,
    plan: &'a Assignment,
    scope: &'a Scope,
    row: &'a Scalar,
}

impl Encoder for Passages<'_, '_> {
    fn query(&mut self, _: &str) -> Result<Embedding, Error> {
        Err(Error::Model)
    }

    fn passage(&mut self, text: &str) -> Result<Option<Embedding>, Error> {
        let b = &mut self.build;
        let model = self.plan.model.identity();
        let mut descriptor = b"ouro/encoder/passage/1".to_vec();
        descriptor.extend(model);
        for value in [&self.scope.0.r#type[..], &self.scope.1, text] {
            descriptor.extend((value.len() as u64).to_le_bytes());
            descriptor.extend(value.as_bytes());
        }
        let id = Hash::of(&descriptor).0;
        if let Some(v) = b.next.get(&id) {
            let Some(left) = b.values.checked_sub(v.len()) else {
                return Ok(None);
            };
            b.values = left;
            return Ok(Some(Embedding {
                model,
                values: v.clone(),
            }));
        }
        if b.saturated {
            return Ok(None);
        }
        let vector = if let Some(v) = b.old.get(&id) {
            Embedding {
                model,
                values: v.clone(),
            }
        } else {
            if b.offline || b.failed.contains(&model) {
                return Ok(None);
            }
            // Reauthorize both the signed selection and the complete input
            // just before dispatch. A queued notification confers no rights.
            if b.service.plans().get(self.scope) != Some(self.plan)
                || !b
                    .service
                    .read_one(Some(b.grant), "state", self.row.key.clone(), None)
                    .ok()
                    .flatten()
                    .and_then(|r| scalar(&r, &self.scope.1, &[]))
                    .is_some_and(|s| s.version == self.row.version && s.text == self.row.text)
            {
                return Ok(None);
            }
            if b.connection.is_none() {
                b.connection = b.service.encoder().ok();
            }
            let Some(c) = b.connection.as_mut() else {
                b.offline = true;
                b.retry = true;
                return Ok(None);
            };
            let result = self.plan.model.bind(c).query(text);
            match result {
                Ok(v) => v,
                Err(_) => {
                    b.retry = true;
                    b.failed.insert(model);
                    b.connection = None;
                    return Ok(None);
                }
            }
        };
        // Bound all selected fields together, including repeated passages.
        let Some(left) = b.values.checked_sub(vector.values.len()) else {
            return Ok(None);
        };
        if !b.next.insert(id, vector.values.clone()) {
            b.saturated = true;
            return Ok(None);
        }
        b.values = left;
        Ok(Some(vector))
    }
}

impl Service {
    pub(in crate::server) fn start_recall(&self) -> io::Result<()> {
        if self.indexer().is_none() {
            return Ok(());
        }
        let (tx, rx) = mpsc::sync_channel(1);
        {
            let mut state = self.store.state();
            if state.notice.is_some() {
                return Ok(());
            }
            state.notice = Some(Notice {
                selected: BTreeSet::new(),
                tx: tx.clone(),
            });
        }
        *self.store.recall.wake.lock().unwrap() = Some(tx);
        let store = Arc::downgrade(&self.store);
        let node = self.node.clone();
        let writers = self.writers.clone();
        std::thread::Builder::new()
            .name("recall".into())
            .spawn(move || {
                let mut cache = Table::default();
                let mut delay = 1;
                loop {
                    let retry = {
                        let Some(store) = store.upgrade() else {
                            break;
                        };
                        let service = Service {
                            store,
                            node: node.clone(),
                            writers: writers.clone(),
                        };
                        service.rebuild(&mut cache)
                    };
                    if retry {
                        match rx.recv_timeout(Duration::from_secs(delay)) {
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                delay = (delay * 2).min(60);
                                continue;
                            }
                            Ok(()) => {}
                        }
                    } else if rx.recv().is_err() {
                        break;
                    }
                    delay = 1;
                }
            })?;
        Ok(())
    }

    fn rebuild(&self, cache: &mut Table) -> bool {
        let Some(grant) = self.indexer() else {
            return false;
        };
        let plans = self.plans();
        if let Some(notice) = self.store.state().notice.as_mut() {
            notice.selected = plans.keys().map(|(c, _)| c.clone()).collect();
        }
        let mut shared = self.store.recall.shared.lock().unwrap();
        if let Some(warm) = shared.restored.take() {
            *cache = warm;
        }
        shared
            .indexes
            .retain(|scope, (plan, _)| plans.get(scope) == Some(plan));
        if plans.is_empty() {
            if !shared.snapshot.is_empty() {
                shared.snapshot.clear();
                shared.generation = shared.generation.saturating_add(1);
                *cache = Table::default();
            }
            return false;
        }
        drop(shared);
        let mut build = Build {
            service: self,
            grant: &grant,
            old: cache,
            next: Table::default(),
            connection: None,
            offline: false,
            failed: BTreeSet::new(),
            retry: false,
            remaining: 32 << 20,
            values: 16 << 20,
            saturated: false,
        };
        let mut indexes = Published::new();
        for (scope, plan) in &plans {
            let Ok(rows) = self.disclosed(Some(&grant), scope, &[]) else {
                continue;
            };
            let space = Some(plan.model.identity());
            let mut index = Index::new(space);
            let complete = rows.iter().try_for_each(|row| {
                build.remaining = build
                    .remaining
                    .checked_sub(row.text.len() + 256)
                    .ok_or(Error::Capacity)?;
                let mut provider = Passages {
                    build: &mut build,
                    plan,
                    scope,
                    row,
                };
                index.replace(Prepared::new(
                    row.field(&scope.1),
                    space,
                    Some(&mut provider),
                )?)
            });
            if complete.is_ok() {
                indexes.insert(scope.clone(), (plan.clone(), Arc::new(index)));
            }
        }
        if self.plans() != plans {
            return true;
        }
        let retry = build.retry;
        let bytes = build.next.encode();
        // Startup may publish the model before the source owners. Retain
        // warm features until the corresponding inputs actually arrive.
        let mut shared = self.store.recall.shared.lock().unwrap();
        if !bytes.is_empty() || !shared.snapshot.is_empty() {
            *cache = build.next;
        }
        shared.indexes = indexes;
        if bytes != shared.snapshot {
            shared.snapshot = bytes;
            shared.generation = shared.generation.saturating_add(1);
        }
        retry
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_participant_has_to_permit_embedding() {
        let mut held = Grant {
            permissions: vec!["r".into(), "x:inference.Embedding".into()],
            ..Default::default()
        };
        assert!(execute(&held));
        held.limits.push(vec!["x:inference.Embedding".into()]);
        assert!(execute(&held));
        held.limits
            .push(vec!["r".into(), "x:inference.Generation".into()]);
        assert!(!execute(&held));
        held.permissions.clear();
        held.limits.clear();
        assert!(!execute(&held));
    }
}
