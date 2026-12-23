// SPDX-License-Identifier: MPL-2.0

//! Reading a node: its organization's files for what is known of it, and
//! its store for what it says now. Nothing here changes anything.

use std::time::Duration;

use crate::navigation::Target;
use serde::Serialize;
use store::{
    Collection, Key,
    client::{Client, navigation::Point},
};

/// How long one call to a node may take before the screen says so.
const WAIT: Duration = Duration::from_secs(10);

/// One node, as its organization's files know it.
#[derive(Serialize)]
pub struct Node {
    /// Its full name, such as `haelan/rosey`: what every other command takes.
    name: String,
    organization: String,
    serial: String,
    address: Option<String>,
    release: Option<String>,
}

/// One condition, as the node's store holds it.
#[derive(Serialize)]
pub struct Condition {
    point: Target,
    namespace: String,
    name: String,
    status: bool,
    reason: String,
    since: String,
    /// What its verdict was judged from, each as a link.
    source: Vec<Target>,
}

/// One type the node holds, with how many records.
#[derive(Serialize)]
pub struct Type {
    point: Target,
    namespace: String,
    r#type: String,
    records: u64,
    /// The type as a person reads it, `ouro get`'s short form: its
    /// version left out where it is the latest the node publishes.
    short: String,
    /// The same of its kind, its namespace, kind and version.
    kind: String,
}

/// One record: its ID, its address as a person reads it, its version and
/// fields in the order the node wrote them, as [`fields`] reads them.
#[derive(Serialize)]
pub struct Record {
    /// The exact store address remains distinct from the short display name.
    point: Target,
    id: String,
    /// `ouro get`'s short form (`host::address::short`): no version where
    /// it is the latest, no ID where the type allows one record, such as
    /// a schema.
    address: String,
    /// The ID as that address writes it; none where it names none.
    named: Option<String>,
    version: u64,
    fields: Vec<(String, String)>,
    /// The whole record as the store's reader reads it, nested as
    /// written: a map a JSON object (its keys sorted), a list an
    /// array, a scalar a string. Null for a type that holds text.
    value: serde_json::Value,
}

/// Runs `work` on a thread of its own and waits for it. The store's client
/// drives its calls on a runtime of its own, which can't start, block or be
/// dropped on one of Tauri's async threads, so every call to a node runs
/// apart from them.
pub(crate) async fn apart<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (done, answer) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = done.send(work());
    });
    answer
        .await
        .unwrap_or_else(|_| Err("the call stopped before it answered".to_owned()))
}

/// The client of `node`'s store, reached and checked as `ouro --node` does.
pub(crate) fn connect(node: &str) -> Result<Client, String> {
    connect_for(node, WAIT)
}

/// The same, for a call that may take up to `wait`.
pub(crate) fn connect_for(node: &str, wait: Duration) -> Result<Client, String> {
    host::nodes::resolve(Some(node), None)?
        .connect(Some(wait))
        .map_err(|err| err.to_string())
}

/// Every node filed in every organization in the client's home.
#[tauri::command]
pub fn nodes() -> Vec<Node> {
    host::nodes::all()
        .into_iter()
        .map(|(organization, node)| Node {
            name: host::nodes::label(&organization, &node),
            organization: organization
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            serial: node.serial.clone(),
            address: node.get("address").map(str::to_owned),
            release: node.get("release").map(str::to_owned),
        })
        .collect()
}

/// What can't be seen now: each organization that's sealed and locked,
/// and what unlocks it; `None` when none is.
#[tauri::command]
pub async fn locked() -> Result<Option<String>, String> {
    apart(|| Ok(host::home::locked_note())).await
}

/// Every condition `node` holds now.
#[tauri::command]
pub async fn conditions(node: String) -> Result<Vec<Condition>, String> {
    apart(move || conditions_of(&node)).await
}

fn conditions_of(node: &str) -> Result<Vec<Condition>, String> {
    let mut client = connect(node)?;
    let conditions = client.conditions(None).map_err(|err| err.to_string())?;
    Ok(conditions
        .into_iter()
        .map(|condition| Condition {
            point: Target::from(Point::Condition {
                namespace: condition.namespace.clone(),
                name: condition.name.clone(),
            }),
            namespace: condition.namespace,
            name: condition.name,
            status: condition.status,
            reason: condition.reason,
            since: condition.since,
            source: condition
                .source
                .iter()
                .map(|text| Target::read(text))
                .collect(),
        })
        .collect())
}

/// Every type `node` lets this client read, with its count.
#[tauri::command]
pub async fn types(node: String) -> Result<Vec<Type>, String> {
    apart(move || types_of(&node)).await
}

fn types_of(node: &str) -> Result<Vec<Type>, String> {
    let mut client = connect(node)?;
    let types = client.types(None).map_err(|err| err.to_string())?;
    let published = host::address::Published::from_schemas(
        types
            .iter()
            .map(|(collection, ..)| (collection.r#type.as_str(), None)),
    );
    Ok(types
        .iter()
        .map(|(collection, records, _bytes)| {
            let kind = store::names::family(&collection.r#type);
            Type {
                point: Target::from(Point::Collection(collection.clone())),
                namespace: collection.namespace().to_owned(),
                short: host::address::short(&collection.r#type, None, &published),
                kind: host::address::short(kind, None, &published),
                r#type: collection.r#type.clone(),
                records: *records,
            }
        })
        .collect())
}

/// Every record of one type on `node`.
#[tauri::command]
pub async fn records(
    node: String,
    namespace: String,
    type_name: String,
) -> Result<Vec<Record>, String> {
    apart(move || records_of(&node, &namespace, &type_name)).await
}

fn records_of(node: &str, namespace: &str, type_name: &str) -> Result<Vec<Record>, String> {
    let mut client = connect(node)?;
    let records = client
        .list(&Collection::new(namespace, type_name))
        .map_err(|err| err.to_string())?;
    // What the node publishes, as `ouro get` reads it to write addresses:
    // every type, and this type's own schema, which says whether a record
    // of it needs an ID.
    let types = client.types(None).map_err(|err| err.to_string())?;
    let schema = format!("{type_name}.schema");
    let text = client
        .get(&Key::new(namespace, &schema, ::config::ONLY))
        .map_err(|err| err.to_string())?
        .map(|record| String::from_utf8_lossy(&record.spec).into_owned());
    let published = host::address::Published::from_schemas(types.iter().map(|(collection, ..)| {
        let r#type = collection.r#type.as_str();
        (r#type, text.as_deref().filter(|_| r#type == schema))
    }));
    Ok(records
        .into_iter()
        .map(|record| {
            let address = host::address::short(type_name, Some(&record.key.id), &published);
            Record::of(record, address)
        })
        .collect())
}

impl Record {
    /// A tracked answer arrives with its exact address. Drawing its fields
    /// needs no additional read of the collection or the original request.
    pub(crate) fn of(record: store::Record, address: String) -> Self {
        Record {
            point: Target::from(Point::from(&record.key)),
            named: address.split_once('/').map(|(_, id)| id.to_owned()),
            address,
            id: record.key.id,
            version: record.version,
            fields: fields(&record.spec),
            value: value(&record.spec),
        }
    }
}

/// One record's whole text, or none if the node holds no such record.
#[tauri::command]
pub async fn text(
    node: String,
    namespace: String,
    type_name: String,
    id: String,
) -> Result<Option<String>, String> {
    apart(move || {
        let mut client = connect(&node)?;
        let record = client
            .get(&Key::new(&namespace, &type_name, &id))
            .map_err(|err| err.to_string())?;
        Ok(record.map(|record| String::from_utf8_lossy(&record.spec).into_owned()))
    })
    .await
}

/// A record's fields, as the store's own reader reads them
/// (`store::Read`): a field a row, a list a row an item, a nested value as
/// indented YAML, its cause last. A record of a type that holds text, not
/// fields (a history tree, a blob), is its text whole, under no name.
fn fields(spec: &[u8]) -> Vec<(String, String)> {
    use ::config::yaml::{Value, render};
    let read = store::Read::of(spec);
    if read.values.is_empty() {
        let text = String::from_utf8_lossy(spec).trim_end().to_owned();
        return if text.is_empty() {
            Vec::new()
        } else {
            vec![(String::new(), text)]
        };
    }
    let mut out = Vec::new();
    for (name, value) in read.values {
        match value {
            Value::Scalar(text) => out.push((name, text)),
            Value::List(items) if items.iter().all(|item| item.as_str().is_some()) => out.extend(
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|item| (name.clone(), item.to_owned())),
            ),
            nested => out.push((name, render(&nested).trim_end().to_owned())),
        }
    }
    out
}

/// A record whole, as [`fields`]'s reader reads it, nested as written;
/// null where it holds text, not fields.
fn value(spec: &[u8]) -> serde_json::Value {
    use ::config::yaml::Value;
    fn json(value: Value) -> serde_json::Value {
        match value {
            Value::Scalar(text) => serde_json::Value::String(text),
            Value::List(items) => serde_json::Value::Array(items.into_iter().map(json).collect()),
            Value::Map(entries) => serde_json::Value::Object(
                entries
                    .into_iter()
                    .map(|(name, value)| (name, json(value)))
                    .collect(),
            ),
        }
    }
    let read = store::Read::of(spec);
    if read.values.is_empty() {
        return serde_json::Value::Null;
    }
    json(Value::Map(read.values))
}

/// One thing a node's trust rests on, as `ouro verify` judges it: what it
/// is, in the host library's words; whether it holds (`None` when it couldn't
/// be judged); and what was found.
#[derive(Serialize)]
pub struct Check {
    what: String,
    description: String,
    holds: Option<bool>,
    detail: String,
}

/// Every check `ouro verify` makes of `node`, judged by the host library.
/// its quote, its release, its pin, its history; or why the node couldn't
/// be attested at all.
#[tauri::command]
pub async fn verify(node: String) -> Result<(Vec<Check>, Option<String>), String> {
    apart(move || {
        let endpoint = host::nodes::resolve(Some(&node), None)?;
        Ok(match host::trust::verified_checks(&endpoint) {
            Ok((_, checks)) => (
                checks
                    .into_iter()
                    .map(|check| Check {
                        what: check.what.to_owned(),
                        description: check.description.to_owned(),
                        holds: check.holds,
                        detail: check.detail,
                    })
                    .collect(),
                None,
            ),
            Err(why) => (Vec::new(), Some(why)),
        })
    })
    .await
}

/// One namespace's config in force, as YAML documents, as `ouro` reads it.
#[tauri::command]
pub async fn in_force(node: String, namespace: String) -> Result<String, String> {
    apart(move || {
        connect(&node)?
            .config(Some(&namespace))
            .map_err(|err| err.to_string())
    })
    .await
}

/// A kind that takes config, from the schema its owner publishes.
#[derive(Serialize)]
pub struct Kind {
    namespace: String,
    r#type: String,
    description: String,
    fields: Vec<Field>,
}

/// One field of a kind's spec, as its schema names it.
#[derive(Serialize)]
pub struct Field {
    name: String,
    /// Its shape: `text`, `bool`, `integer`, `list`, `map`, and a format's
    /// name where it has one.
    shape: String,
    required: bool,
    description: String,
    choices: Vec<String>,
    /// What its number counts, such as `bytes`, where the schema says.
    unit: String,
    /// `fact` or `measurement`, where the schema says.
    value: String,
    /// What the field's value names, where the schema marks it: a type,
    /// `record` or `condition`.
    link: String,
    /// The words to show in place of its name, where the schema gives any.
    label: String,
    /// Whether a table of the type's records has a column for it.
    shown: bool,
    /// Its good values and its bad ones, where the schema marks any: commas
    /// between, `*` for any value.
    good: String,
    bad: String,
}

/// A value's text under `key`, or empty.
fn said(value: &::config::yaml::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(::config::yaml::Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// A schema's root and its fields, as its owner wrote them. Which of them a
/// table shows is the console's rule (`view::marked`).
fn schema_of(text: &str) -> Option<(::config::yaml::Value, Vec<Field>)> {
    let (_, root) = ::config::yaml::parse(text).ok()?.into_iter().next()?;
    let marked = view::marked::read("", "", text)?;
    let columns = marked.columns();
    let fields = match root.get("fields") {
        Some(::config::yaml::Value::List(fields)) => fields
            .iter()
            .map(|field| Field {
                name: said(field, "name"),
                shape: match said(field, "format") {
                    format if format.is_empty() => said(field, "type"),
                    format => format,
                },
                required: said(field, "required") == "true",
                description: said(field, "description"),
                choices: match field.get("choices") {
                    Some(::config::yaml::Value::List(choices)) => choices
                        .iter()
                        .filter_map(|c| c.as_str().map(str::to_owned))
                        .collect(),
                    _ => Vec::new(),
                },
                unit: said(field, "unit"),
                value: said(field, "value"),
                link: said(field, store::links::MARK),
                label: said(field, "label"),
                shown: columns.iter().any(|c| c.name == said(field, "name")),
                good: said(field, "good"),
                bad: said(field, "bad"),
            })
            .collect(),
        _ => Vec::new(),
    };
    Some((root, fields))
}

/// Every kind on `node` that takes config, a facet's included, from the
/// schemas the node publishes; what it observes, its secrets and intents
/// with a lifetime aren't config.
#[tauri::command]
pub async fn kinds(node: String) -> Result<Vec<Kind>, String> {
    apart(move || {
        let mut client = connect(&node)?;
        let schemas: Vec<Collection> = client
            .types(None)
            .map_err(|err| err.to_string())?
            .into_iter()
            .map(|(collection, _, _)| collection)
            .filter(|c| c.r#type.ends_with(".schema"))
            .collect();
        let mut kinds = Vec::new();
        for schema in schemas {
            let records = client.list(&schema).map_err(|err| err.to_string())?;
            let Some(record) = records.first() else {
                continue;
            };
            // A kind's schema, not a namespace's own (`time.schema`, which
            // describes the namespace); config is an intent kept until it's
            // replaced, with no lifetime (a reboot is an intent too, but one
            // with a lifetime), as the view crate reads a schema's class.
            let described = schema.r#type.trim_end_matches(".schema");
            if !host::address::versioned(described)
                || view::class::Class::of(Some(&record.spec)) != view::class::Class::Intent(None)
            {
                continue;
            }
            let text = String::from_utf8_lossy(&record.spec);
            let Some((root, fields)) = schema_of(&text) else {
                continue;
            };
            kinds.push(Kind {
                description: said(&root, "description"),
                r#type: schema.r#type.trim_end_matches(".schema").to_owned(),
                namespace: schema.namespace().to_owned(),
                fields,
            });
        }
        Ok(kinds)
    })
    .await
}

/// What a type is, from the schema its owner publishes: the type's own
/// words, its class, and each field's.
#[derive(Serialize)]
pub struct Described {
    namespace: String,
    /// The type described, such as `network.Link.v1.state`.
    r#type: String,
    /// Its class as the console names it: `intent`, `intent, kept 1 h`,
    /// `state` or `secret`.
    class: String,
    description: String,
    fields: Vec<Field>,
    /// Whether a person can chat through it: its schema says `chat`.
    chat: bool,
    /// The exact answer collection declared by a request.
    result: Option<String>,
    /// The tab its records are on, where the schema names one.
    tab: String,
    /// What one of its records is called, where the schema says.
    label: String,
    /// For a config kind, the type that reports on its documents, if one does.
    observed_by: String,
}

/// Every schema `node` publishes, of every class: what the screens show
/// beside a type or a field, so nothing about one type is written here.
#[tauri::command]
pub async fn schemas(node: String) -> Result<Vec<Described>, String> {
    apart(move || {
        let mut client = connect(&node)?;
        let schemas: Vec<Collection> = client
            .types(None)
            .map_err(|err| err.to_string())?
            .into_iter()
            .map(|(collection, _, _)| collection)
            .filter(|c| c.r#type.ends_with(".schema"))
            .collect();
        let mut described = Vec::new();
        for schema in schemas {
            let records = client.list(&schema).map_err(|err| err.to_string())?;
            let Some(record) = records.first() else {
                continue;
            };
            let Some((root, fields)) = schema_of(&String::from_utf8_lossy(&record.spec)) else {
                continue;
            };
            let ty = schema.r#type.trim_end_matches(".schema");
            let request = Collection::new(schema.namespace(), ty);
            let binding = store::request::Binding::read(&request, &record.spec);
            described.push(Described {
                class: view::class::Class::of(Some(&record.spec)).to_string(),
                description: said(&root, "description"),
                r#type: ty.to_owned(),
                namespace: schema.namespace().to_owned(),
                fields,
                chat: said(&root, "chat") == "yes",
                result: binding.map(|b| b.result.r#type),
                tab: said(&root, "tab"),
                label: said(&root, "label"),
                observed_by: said(&root, "observed-by"),
            });
        }
        Ok(described)
    })
    .await
}

/// The recent past of one record's measurements, as the node keeps it at
/// the type's address plus `.series`: `window`, and each field's points
/// (`at`, `value`); none where the node keeps none.
#[tauri::command]
pub async fn series(
    node: String,
    namespace: String,
    type_name: String,
    id: String,
) -> Result<Option<serde_json::Value>, String> {
    apart(move || {
        let mut client = connect(&node)?;
        let key = store::Key::new(
            &namespace,
            &format!("{type_name}{}", store::series::SUFFIX),
            &id,
        );
        let record = client.get(&key).map_err(|err| err.to_string())?;
        Ok(record.map(|record| value(&record.spec)))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_schemas_marks_reach_the_screen() {
        let marked = "type: map\nfields:\n  - name: phase\n    type: text\n    label: how it stands\n    shown: yes\n    good: open\n    bad: shut,stuck\n  - name: serial\n    type: text\n";
        let (_, fields) = schema_of(marked).unwrap();
        let [phase, serial] = fields.as_slice() else {
            panic!("two fields");
        };
        assert_eq!(phase.label, "how it stands");
        assert_eq!(
            (phase.good.as_str(), phase.bad.as_str()),
            ("open", "shut,stuck")
        );
        assert!(phase.shown);
        assert!(!serial.shown && serial.label.is_empty() && serial.good.is_empty());
        // A schema that marks no field shown shows them all, as the console does.
        let (_, fields) = schema_of(&marked.replace("    shown: yes\n", "")).unwrap();
        assert!(fields.iter().all(|field| field.shown));
    }
}
