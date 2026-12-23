// SPDX-License-Identifier: MPL-2.0
//! Only this adapter has access to the store connection. No tool can
//! resolve a new endpoint, select a writer, or request a sensitive read.
use super::{Json, Reader, keys, next, number, optional, quote, text};
use host::endpoint::Endpoint;
use std::{io, time::Duration};
use store::{
    Collection, Key, Read,
    api::store::{SearchHit, SearchRequest},
    client::{
        Client,
        navigation::{self, Direction, Point},
    },
};

pub struct Node {
    endpoint: Endpoint,
    label: String,
}

impl Node {
    pub fn new(target: &str, credentials: &str) -> io::Result<Self> {
        let invalid =
            || io::Error::other("expected a filed organization/node and explicit credentials");
        let (organization, name) = target.split_once('/').ok_or_else(invalid)?;
        if organization.is_empty()
            || name.is_empty()
            || name.contains('/')
            || credentials.is_empty()
        {
            return Err(invalid());
        }
        let (folder, filed) = host::nodes::find(target).map_err(|_| invalid())?;
        // Resolve only the filed address. The interactive resolver may
        // discover and save a different address on a failed connection.
        let endpoint = Endpoint::named(
            filed.get("address").ok_or_else(invalid)?.to_owned(),
            credentials.into(),
            &folder,
            &filed.serial,
        )?;
        Ok(Self {
            endpoint,
            label: target.into(),
        })
    }
}
impl Reader for Node {
    fn tools(&self) -> &'static Json {
        static TOOLS: std::sync::LazyLock<Json> = std::sync::LazyLock::new(|| {
            super::parse(include_str!("node.json")).expect("checked tool definitions")
        });
        &TOOLS
    }
    fn query(&mut self, name: &str, args: &Json) -> Option<String> {
        let mut client = self
            .endpoint
            .connect_once(Some(Duration::from_secs(40)))
            .ok()?;
        let data = query(&mut client, name, args)?;
        Some(format!(r#"{{"source":{},{} }}"#, quote(&self.label), data))
    }
}

fn count(args: &Json, default: usize, max: usize) -> Option<u32> {
    let n = number(args, "limit", default)?;
    (1..=max).contains(&n).then_some(n as u32)
}
fn integer(args: &Json, k: &str) -> Option<Option<u64>> {
    match args.get(k) {
        Some(Json::Number(n)) => Some(Some(n.parse().ok()?)),
        None => Some(None),
        _ => None,
    }
}
fn opt(v: Option<&str>) -> String {
    v.map(quote).unwrap_or_else(|| "null".into())
}
fn collection(args: &Json) -> Option<Collection> {
    let c = Collection::of(text(args, "kind")?);
    Point::Collection(c.clone()).valid().then_some(c)
}
fn key(args: &Json) -> Option<Key> {
    let c = collection(args)?;
    let key = Key::new(c.namespace(), &c.r#type, text(args, "id")?);
    Point::Record(key.clone()).valid().then_some(key)
}
fn locator(k: &Key) -> String {
    format!(r#""kind":{},"id":{}"#, quote(&k.r#type), quote(&k.id))
}
fn scalar(bytes: &[u8], name: &str) -> Option<String> {
    let values = Read::declaration(bytes)?;
    Some(values.get(name)?.as_str()?.into())
}

fn body(data: &[u8], args: &Json) -> Option<String> {
    let at = number(args, "offset", 0)?;
    let selected;
    let field = optional(args, "field")?;
    let s = if let Some(name) = &field {
        selected = scalar(data, name)?;
        &selected
    } else {
        std::str::from_utf8(data).ok()?
    };
    if !s.is_char_boundary(at) {
        return None;
    }
    let end = s.floor_char_boundary((at + 8192).min(s.len()));
    Some(format!(
        r#""field":{},"offset":{},"text":{},"next":{}"#,
        opt(field.as_deref()),
        at,
        quote(&s[at..end]),
        next((end < s.len()).then_some(end))
    ))
}

fn direct(client: &mut Client, args: &Json, describe: bool) -> Option<String> {
    if !(if describe {
        keys(args, &["kind", "version", "offset"])
    } else {
        keys(args, &["kind", "id", "version", "field", "offset"])
    }) {
        return None;
    }
    let root = if describe {
        Point::Collection(collection(args)?)
    } else {
        Point::Record(key(args)?)
    };
    let expected = integer(args, "version")?;
    if number(args, "offset", 0)? != 0 && expected.is_none() {
        return None;
    }
    let row = navigation::read(client, &root, describe).ok()??;
    if expected.is_some_and(|v| v != row.version) {
        return None;
    }
    Some(format!(
        r#"{},"version":{},{}"#,
        locator(&row.key),
        row.version,
        body(&row.spec, args)?
    ))
}

fn retained(client: &mut Client, args: &Json) -> Option<String> {
    if !keys(
        args,
        &[
            "kind", "id", "change", "hash", "section", "setAside", "offset", "field",
        ],
    ) {
        return None;
    }
    let key = key(args)?;
    let Json::Bool(set_aside) = args.get("setAside")? else {
        return None;
    };
    let change = integer(args, "change")??;
    let hash = text(args, "hash")?;
    let section = text(args, "section")?;
    let hit = SearchHit {
        key: Some(key.clone().into()),
        change: Some(change),
        hash: hash.to_owned(),
        section: section.to_owned(),
        set_aside: *set_aside,
        ..Default::default()
    };
    let bytes = client.read_retained(hit).ok()??;
    Some(format!(
        r#"{},"change":{},"hash":{},"section":{},"setAside":{},{}"#,
        locator(&key),
        change,
        quote(hash),
        quote(section),
        set_aside,
        body(&bytes, args)?
    ))
}

fn search(client: &mut Client, args: &Json) -> Option<String> {
    if !keys(
        args,
        &[
            "scope",
            "namespace",
            "kind",
            "id",
            "field",
            "value",
            "text",
            "skip",
            "limit",
            "change",
        ],
    ) {
        return None;
    }
    let scope = match optional(args, "scope")?.as_deref().unwrap_or("live") {
        "live" => 0,
        "history" => 1,
        "both" => 2,
        _ => return None,
    };
    let change = integer(args, "change")?;
    if change.is_some() && scope != 1 {
        return None;
    }
    let request = SearchRequest {
        scope,
        change,
        namespace: optional(args, "namespace")?,
        kind: optional(args, "kind")?,
        id: optional(args, "id")?,
        field: optional(args, "field")?,
        value: optional(args, "value")?,
        text: optional(args, "text")?,
        skip: number(args, "skip", 0)? as u64,
        limit: count(args, 10, 32)?,
    };
    let page = client.search(request).ok()?;
    let mut hits = Vec::new();
    for h in page.hits {
        let key: Key = h.key?.into();
        let source = match (h.version, h.change) {
            (Some(v), None) => format!(r#""version":{v}"#),
            (None, Some(n)) => format!(
                r#""change":{},"hash":{},"section":{},"setAside":{}"#,
                n,
                quote(&h.hash),
                quote(&h.section),
                h.set_aside
            ),
            _ => return None,
        };
        hits.push(format!(
            r#"{{{},{},"path":{},"offset":{}}}"#,
            locator(&key),
            source,
            quote(&h.path),
            h.offset
        ));
    }
    Some(format!(
        r#""hits":[{}],"next":{},"complete":{}"#,
        hits.join(","),
        next(page.next.map(|n| n as usize)),
        page.complete
    ))
}

fn navigate(client: &mut Client, args: &Json) -> Option<String> {
    if !keys(args, &["root", "direction", "after", "limit"]) {
        return None;
    }
    let root = navigation::parse(text(args, "root")?).ok()?;
    let direction = match text(args, "direction")? {
        "links" => Direction::Links,
        "members" => Direction::Members,
        "references" => Direction::References,
        "history" => Direction::History,
        "why" => Direction::Why,
        _ => return None,
    };
    let batch = navigation::follow(
        client,
        direction,
        &root,
        optional(args, "after")?.as_deref(),
        count(args, 12, 32)?,
    )
    .ok()?;
    let edges = batch
        .rows
        .iter()
        .map(|edge| {
            format!(
                r#"{{"source":{},"role":{},"field":{},"target":{},"targetField":{}}}"#,
                quote(&navigation::address(&edge.source)),
                quote(edge.role.as_str()),
                quote(&edge.field),
                quote(&navigation::address(&edge.target)),
                opt(edge.target_field.as_deref())
            )
        })
        .collect::<Vec<_>>();
    Some(format!(
        r#""edges":[{}],"next":{}"#,
        edges.join(","),
        opt(batch.next.as_deref())
    ))
}

fn query(client: &mut Client, name: &str, args: &Json) -> Option<String> {
    match name {
        "list_types" if keys(args, &["namespace", "skip", "limit"]) => {
            let rows = client.types(optional(args, "namespace")?.as_deref()).ok()?;
            super::catalog(rows.into_iter().map(|(c, n, _)| (c, n)), args)
        }
        "list_records" if keys(args, &["kind", "after", "limit"]) => {
            let (rows, after) = client
                .list_page(
                    &collection(args)?,
                    optional(args, "after")?.as_deref(),
                    count(args, 12, 32)?,
                )
                .ok()?;
            let list = rows
                .iter()
                .map(|r| format!(r#"{{{},"version":{}}}"#, locator(&r.key), r.version))
                .collect::<Vec<_>>();
            Some(format!(
                r#""records":[{}],"next":{}"#,
                list.join(","),
                opt(after.as_deref())
            ))
        }
        "read_record" => direct(client, args, false),
        "describe" => direct(client, args, true),
        "read_retained" => retained(client, args),
        "search_records" => search(client, args),
        "navigate" => navigate(client, args),
        "recall" => recall(client, args),
        _ => None,
    }
}

#[cfg(all(test, feature = "integration"))]
mod tests;

// Only the node selects an encoder or handles derived data.
fn recall(client: &mut Client, args: &Json) -> Option<String> {
    use store::api::store::{MatchField, RecallRequest};
    if !keys(args, &["kind", "field", "text", "limit", "where"]) {
        return None;
    }
    let field = text(args, "field")?;
    let request = RecallRequest {
        collection: Some(collection(args)?.into()),
        field: field.into(),
        text: text(args, "text")?.into(),
        limit: count(args, 5, 12)?,
        filters: super::filters(args)?
            .into_iter()
            .map(|(k, v)| MatchField {
                field: k.into(),
                value: v.into(),
            })
            .collect(),
    };
    let page = client.recall(request).ok()?;
    let mut passages = Vec::new();
    for hit in page.hits {
        let key = hit.key?;
        let semantic = hit.cosine.map_or_else(String::new, |v| {
            format!(r#","cosine":{v},"score":{}"#, hit.score)
        });
        passages.push(format!(r#"{{"kind":{},"id":{},"field":{},"version":{},"start":{},"end":{},"bm25":{}{semantic},"text":{}}}"#,quote(&key.r#type),quote(&key.id),quote(field),hit.version,hit.start,hit.end,hit.bm25,quote(&hit.text)));
    }
    let mut status = page
        .pending
        .map_or_else(String::new, |n| format!(r#","pending":{n}"#));
    if page.encoder_unavailable {
        status.push_str(r#","encoderUnavailable":true"#);
    }
    Some(format!(r#""hits":[{}]{status}"#, passages.join(",")))
}
