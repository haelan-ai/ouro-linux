// SPDX-License-Identifier: MPL-2.0

//! Lookup and pagination see the ordinary reader's output, including the
//! currently applicable link rules. A page carries locations only.
use super::{Collection, Grant, Key, Reader, Record, Service};
use crate::{
    Phase,
    api::store::{RetainedValue, SearchHit, SearchPage, SearchRequest},
    server::archive::Snapshot,
};
use protocol::client::search::{Collector, Document, Query, Scope, Source, child};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tonic::Status;

const CHANGE: &str = "history.Change.v1.state";
const BLOB: &str = "history.Blob.v1.state";
const TREE: &str = "history.Tree.v1.state";

#[derive(Default)]
pub(crate) struct SearchCache(Mutex<Documents>);

#[derive(Default)]
pub(super) struct Documents {
    // Two revisions share work only when the complete disclosed bytes agree.
    bodies: BTreeMap<Vec<u8>, Arc<Document>>,
    bytes: usize,
}

fn flatten(doc: &mut Document, path: &str, value: yaml::Value) {
    match value {
        yaml::Value::Scalar(v) => doc.push(path.to_owned(), v),
        yaml::Value::Map(fields) => {
            for (name, v) in fields {
                flatten(doc, &child(path, &name), v);
            }
        }
        yaml::Value::List(items) => {
            for (i, v) in items.into_iter().enumerate() {
                flatten(doc, &child(path, &i.to_string()), v);
            }
        }
    }
}

impl Documents {
    pub(super) fn index(&mut self, spec: &[u8]) -> Option<Arc<Document>> {
        if let Some(doc) = self.bodies.get(spec) {
            return Some(doc.clone());
        }
        if spec.len() > 2 << 20 {
            return None;
        }
        let text = std::str::from_utf8(spec).ok()?;
        let mut doc = Document::default();
        match yaml::parse(text) {
            Ok(docs) if !docs.is_empty() => {
                let many = docs.len() > 1;
                for (i, (_, value)) in docs.into_iter().enumerate() {
                    let path = if many { format!("/{i}") } else { String::new() };
                    flatten(&mut doc, &path, value);
                }
            }
            _ => doc.push(String::new(), text.to_owned()),
        }
        let size = doc.bytes() + spec.len() + 128;
        let doc = Arc::new(doc);
        if size <= 16 << 20 {
            if self.bytes + size > 16 << 20 {
                *self = Self::default();
            }
            self.bodies.insert(spec.to_vec(), doc.clone());
            self.bytes += size;
        }
        Some(doc)
    }
}

fn permits_history(reader: &Reader<'_>) -> bool {
    [CHANGE, BLOB, TREE].iter().all(|ty| {
        let c = Collection::new("history", ty);
        reader.permits(&c) && !reader.state.secrets.contains(&c)
    })
}

impl Service {
    pub(in crate::server) async fn read_source(
        &self,
        grant: Option<Grant>,
        hit: SearchHit,
    ) -> Result<RetainedValue, Status> {
        let (Some(key), Some(number), None) = (hit.key, hit.change, hit.version) else {
            return Err(Status::invalid_argument(
                "expected a retained record location",
            ));
        };
        if !permits_history(&self.reader(&mut self.store.state(), grant.as_ref())) {
            return Ok(RetainedValue::default());
        }
        let saved = self
            .store
            .archive
            .read()
            .await
            .ok_or_else(|| Status::unavailable("history unavailable"))?;
        let service = self.clone();
        tokio::task::spawn_blocking(move || {
            let catalog = service.capture_catalog(grant.as_ref(), Some(&key.namespace), |_| false);
            catalog.projected(|reader, _, known| {
                let mut answer = RetainedValue::default();
                if permits_history(reader) {
                    let query = Query {
                        scope: Scope::History,
                        namespace: Some(key.namespace),
                        kind: Some(key.r#type),
                        id: Some(key.id),
                        ..Query::default()
                    };
                    past(
                        reader,
                        known,
                        &saved,
                        &query,
                        Some(number),
                        |row, source| {
                            if let Source::Change(_, hash, aside, section) = source
                                && hash == hit.hash
                                && aside == hit.set_aside
                                && section == hit.section
                            {
                                answer.spec = Some(row.spec);
                                return false;
                            }
                            true
                        },
                    );
                }
                answer
            })
        })
        .await
        .map_err(|_| Status::internal("history unavailable"))
    }

    pub(in crate::server) async fn search_page(
        &self,
        grant: Option<Grant>,
        request: SearchRequest,
    ) -> Result<SearchPage, Status> {
        let query = Query {
            scope: match request.scope {
                0 if request.change.is_none() => Scope::Live,
                1 => Scope::History,
                2 if request.change.is_none() => Scope::Both,
                _ => return Err(Status::invalid_argument("invalid search scope or change")),
            },
            namespace: request.namespace,
            kind: request.kind,
            id: request.id,
            field: request.field,
            value: request.value,
            text: request.text,
        };
        let skip = usize::try_from(request.skip)
            .map_err(|_| Status::invalid_argument("invalid offset"))?;
        let limit = request.limit as usize;
        if query.page(skip, limit).is_none() {
            return Err(Status::invalid_argument("invalid search bounds"));
        }
        let history = query.scope != Scope::Live;
        let allowed =
            history && permits_history(&self.reader(&mut self.store.state(), grant.as_ref()));
        let snapshot = if allowed {
            self.store.archive.read().await
        } else {
            None
        };
        let service = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut cache = service
                .store
                .search
                .0
                .try_lock()
                .map_err(|_| Status::resource_exhausted("search busy"))?;
            let catalog =
                service.capture_catalog(grant.as_ref(), query.namespace.as_deref(), |key| {
                    query.scope != Scope::History && query.selects(key)
                });
            let mut run = Run {
                cache: &mut cache,
                page: query.page(skip, limit).unwrap(),
                complete: !allowed || snapshot.is_some(),
            };
            catalog.projected(|reader, rows, known| {
                if query.scope != Scope::History {
                    for row in rows {
                        if let Some(shown) = reader.record(row, None)
                            && !run.add(&shown, Source::Live(Some(shown.version)))
                        {
                            return;
                        }
                    }
                }
                if history && permits_history(reader) {
                    if let Some(saved) = snapshot {
                        let done = past(
                            reader,
                            known,
                            &saved,
                            &query,
                            request.change,
                            |shown, source| run.add(&shown, source),
                        );
                        run.complete &= done;
                    } else {
                        run.complete = false;
                    }
                }
            });
            let page = run.page.finish();
            let hits = page
                .hits
                .into_iter()
                .map(|hit| {
                    let mut output = SearchHit {
                        key: Some(hit.key.into()),
                        path: hit.path,
                        offset: hit.offset as u64,
                        ..Default::default()
                    };
                    match hit.source {
                        Source::Live(v) => output.version = v,
                        Source::Change(n, h, aside, section) => {
                            output.section = section.into();
                            output.change = Some(n);
                            output.hash = h;
                            output.set_aside = aside;
                        }
                        Source::Entry(_) => unreachable!("portable ring only"),
                    }
                    output
                })
                .collect();
            Ok(SearchPage {
                hits,
                next: page.next.map(|x| x as u64),
                complete: run.complete,
            })
        })
        .await
        .map_err(|_| Status::internal("search unavailable"))?
    }
}

struct Run<'a> {
    cache: &'a mut Documents,
    page: Collector<'a>,
    complete: bool,
}

fn historical(key: Key, text: &str) -> Record {
    Record {
        key,
        version: 0,
        spec: text.as_bytes().to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    }
}

impl Run<'_> {
    fn add(&mut self, shown: &Record, source: Source) -> bool {
        let Some(doc) = self.cache.index(&shown.spec) else {
            self.complete = false;
            return true;
        };
        self.page.visit(&shown.key, source, &doc)
    }
}

// Both discovery and a subsequent source read use the same two projections.
// A saved protection marker may predate today's schema. Never request a writer reveal.
fn body(reader: &Reader<'_>, key: Key, text: &str) -> Option<Record> {
    let blob = historical(Key::of(BLOB, "saved"), text);
    let mut row = reader.record(&blob, None)?;
    row.key = key;
    reader.record(&row, None)
}

pub(super) fn past(
    reader: &Reader<'_>,
    known: &BTreeMap<Collection, (u64, u64)>,
    saved: &Snapshot,
    query: &Query,
    only: Option<u64>,
    mut visit: impl FnMut(Record, Source) -> bool,
) -> bool {
    let history = &saved.history;
    let mut complete = true;
    let selected = |key: &Key| {
        query.selects(key)
            && known.contains_key(&key.collection())
            && !reader.state.secrets.contains(&key.collection())
            && reader.permits(&key.collection())
    };
    for (hash, change) in history.changes().rev() {
        if only.is_some_and(|n| n != change.number) {
            continue;
        }
        let source = |section| {
            Source::Change(
                change.number,
                hash.to_string(),
                saved.aside.contains(&hash),
                section,
            )
        };
        let metadata = Key::of(CHANGE, &change.number.to_string());
        if query.selects(&metadata) {
            use yaml::Value::{Map, Scalar};
            let mut fields = vec![
                ("hash".into(), Scalar(hash.to_string())),
                ("time".into(), Scalar(change.time.to_string())),
                ("requester".into(), Scalar(change.requester.clone())),
                ("tree".into(), Scalar(change.tree.to_string())),
            ];
            for (name, item) in [
                ("parent", change.parent),
                ("observed", change.observed),
                ("memory", change.memory),
            ] {
                if let Some(id) = item {
                    fields.push((name.into(), Scalar(id.to_string())));
                }
            }
            if let Some(signer) = &change.signer {
                fields.push(("signer".into(), Scalar(signer.clone())));
            }
            let text = yaml::render(&Map(fields));
            if let Some(row) = reader.record(&historical(metadata, &text), None)
                && !visit(row, source("change"))
            {
                return complete;
            }
        }
        for (tree, settings) in [(Some(change.tree), true), (change.records, false)] {
            let Some(tree) = tree else { continue };
            let Some(entries) = history.entries(&tree) else {
                complete = false;
                continue;
            };
            for (name, text) in entries {
                let key = if settings {
                    crate::configuration::document_key(name)
                } else {
                    crate::links::key(name)
                };
                let Some(key) = key else { continue };
                if !selected(&key) {
                    continue;
                }
                let Some(text) = text else {
                    complete = false;
                    continue;
                };
                if let Some(row) = body(reader, key, text)
                    && !visit(
                        row,
                        source(if settings { "configuration" } else { "saved" }),
                    )
                {
                    return complete;
                }
            }
        }
        if let Some(id) = change.observed {
            if let Some(text) = history.blob(&id) {
                for section in text
                    .strip_prefix("--- ")
                    .into_iter()
                    .flat_map(|s| s.split("\n--- "))
                {
                    let Some((name, body_text)) = section.split_once('\n') else {
                        continue;
                    };
                    if let Some(key) = crate::links::key(name)
                        && selected(&key)
                        && let Some(row) = body(reader, key, body_text)
                        && !visit(row, source("observed"))
                    {
                        return complete;
                    }
                }
            } else {
                complete = false;
            }
        }
        if let Some(id) = change.memory {
            let key = Key::of(BLOB, &id.to_string());
            if query.selects(&key)
                && let Some(text) = history.blob(&id)
                && let Some(row) = reader.record(&historical(key, text), None)
                && !visit(row, source("memory"))
            {
                return complete;
            }
        }
    }
    complete
}
