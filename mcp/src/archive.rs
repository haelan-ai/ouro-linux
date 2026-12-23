// SPDX-License-Identifier: MPL-2.0
//! Standalone private projection selected by the host.
use super::{Json, keys, next, number, optional, quote, text};
use ouro::client::{
    ScopedAddress,
    archive::{Archive, Entry},
    recall::Index,
    search::Query,
};

pub struct Local {
    archive: Archive,
    index: Index,
}

impl Local {
    pub fn open(archive: Archive) -> Self {
        let mut index = Index::default();
        // A corpus can fit the archive but exceed the postings budget.
        // A refused opening leaves an empty cache and exact direct scoring.
        let _ = archive
            .reader(|_| true)
            .index(&mut index, &Query::default(), &[], None);
        Self { archive, index }
    }
}

impl super::Reader for Local {
    fn tools(&self) -> &'static Json {
        static TOOLS: std::sync::LazyLock<Json> = std::sync::LazyLock::new(|| {
            super::parse(include_str!("archive.json")).expect("checked tool definitions")
        });
        &TOOLS
    }
    fn query(&mut self, name: &str, args: &Json) -> Option<String> {
        let data = match name {
            "list_types" if keys(args, &["namespace", "skip", "limit"]) => {
                let namespace = optional(args, "namespace")?;
                let mut types = std::collections::BTreeMap::new();
                for row in self.archive.reader(|_| true).entries() {
                    if namespace.as_ref().is_none_or(|n| n == row.key.namespace()) {
                        *types.entry(row.key.collection()).or_insert(0) += 1;
                    }
                }
                super::catalog(types.into_iter(), args)
            }
            "recall" => recall(&self.archive, &self.index, args),
            "search_records" => search(&self.archive, args),
            "read_record" => read(&self.archive, args),
            _ => None,
        }?;
        Some(format!(
            r#"{{"source":{},"historical":true,{}}}"#,
            quote(self.archive.source()),
            data
        ))
    }
}

fn location(key: &ScopedAddress) -> String {
    format!(r#""kind":{},"id":{}"#, quote(&key.r#type), quote(&key.id))
}
fn neighbor(key: Option<&ScopedAddress>) -> String {
    key.map_or_else(|| "null".into(), |k| format!("{{{}}}", location(k)))
}

// Full fields remain available through an explicit read. Bound even the
// directory of names and small metadata on a hostile archive.
fn metadata(row: &Entry, field: Option<&str>) -> Option<String> {
    let mut pairs = Vec::new();
    let mut len = 0;
    for (name, value) in &row.fields {
        if Some(name.as_str()) == field {
            continue;
        }
        let value = if value.len() <= 128 {
            quote(value)
        } else {
            "null".to_owned()
        };
        let pair = format!("{}:{}", quote(name), value);
        len += pair.len() + 1;
        if len > 8192 {
            return None;
        }
        pairs.push(pair);
    }
    Some(format!("{{{}}}", pairs.join(",")))
}

fn search(archive: &Archive, args: &Json) -> Option<String> {
    if !keys(
        args,
        &[
            "namespace",
            "kind",
            "id",
            "field",
            "value",
            "text",
            "where",
            "newest",
            "skip",
            "limit",
        ],
    ) {
        return None;
    }
    let q = Query {
        namespace: optional(args, "namespace")?,
        kind: optional(args, "kind")?,
        id: optional(args, "id")?,
        field: optional(args, "field")?,
        value: optional(args, "value")?,
        text: optional(args, "text")?,
        ..Query::default()
    };
    let newest = match args.get("newest") {
        None => true,
        Some(Json::Bool(b)) => *b,
        _ => return None,
    };
    let limit = number(args, "limit", 5)?;
    if !(1..=12).contains(&limit) {
        return None;
    }
    let exact = super::filters(args)?;
    let reader = archive.reader(|_| true);
    let page = reader.search(&q, &exact, newest, number(args, "skip", 0)?, limit)?;
    let mut hits = Vec::new();
    for hit in page.hits {
        let field = hit.path.strip_prefix('/')?;
        let row = reader.get(&hit.key)?;
        let s = row.fields.get(field)?;
        let start = s.ceil_char_boundary(hit.offset.saturating_sub(100));
        let end = s.floor_char_boundary((hit.offset + 260).min(s.len()));
        hits.push(format!(
            r#"{{{},"field":{},"offset":{},"previewStart":{},"preview":{},"otherFields":{}}}"#,
            location(&hit.key),
            quote(field),
            hit.offset,
            start,
            quote(&s[start..end]),
            metadata(row, Some(field))?
        ));
    }
    Some(format!(
        r#""hits":[{}],"next":{}"#,
        hits.join(","),
        next(page.next)
    ))
}

fn read(archive: &Archive, args: &Json) -> Option<String> {
    if !keys(args, &["kind", "id", "field", "offset"]) {
        return None;
    }
    let kind = text(args, "kind")?;
    let key = ScopedAddress::of(kind, text(args, "id")?);
    let reader = archive.reader(|_| true);
    let row = reader.get(&key)?;
    let (before, after) = reader.neighbors(&key)?;
    let field = optional(args, "field")?;
    let at = number(args, "offset", 0)?;
    let slice = match field.as_deref() {
        None if at == 0 => String::new(),
        None => return None,
        Some(name) => {
            let s = row.fields.get(name)?;
            if !s.is_char_boundary(at) {
                return None;
            }
            let end = s.floor_char_boundary((at + 8192).min(s.len()));
            format!(
                r#","field":{},"offset":{},"text":{},"next":{}"#,
                quote(name),
                at,
                quote(&s[at..end]),
                next((end < s.len()).then_some(end))
            )
        }
    };
    Some(format!(
        r#"{},"previous":{},"following":{},"otherFields":{}{}"#,
        location(&key),
        neighbor(before),
        neighbor(after),
        metadata(row, field.as_deref())?,
        slice
    ))
}

fn recall(archive: &Archive, index: &Index, args: &Json) -> Option<String> {
    if !keys(
        args,
        &["namespace", "kind", "id", "field", "text", "where", "limit"],
    ) {
        return None;
    }
    let limit = number(args, "limit", 5)?;
    if !(1..=12).contains(&limit) {
        return None;
    }
    let q = Query {
        namespace: optional(args, "namespace")?,
        kind: optional(args, "kind")?,
        id: optional(args, "id")?,
        field: optional(args, "field")?,
        text: Some(text(args, "text")?.into()),
        ..Default::default()
    };
    let reader = archive.reader(|_| true);
    let hits = reader
        .indexed(index, &q, &super::filters(args)?, limit, None)
        .ok()?
        .hits;
    let mut passages = Vec::new();
    for hit in &hits {
        passages.push(super::passage(hit, reader.excerpt(hit)?));
    }
    Some(format!(r#""hits":[{}]"#, passages.join(",")))
}
