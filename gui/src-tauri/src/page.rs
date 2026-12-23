// SPDX-License-Identifier: MPL-2.0

//! The node's page: the lines its systems ask for, as the console's Node
//! tab shows them. A type whose schema marks it `line: <label>` gives each
//! of its records a line; of its fields, those marked `shown: yes` are
//! shown, judged good or bad by the schema's own marks. A type on a tab is
//! read the same way, as the console's table shows it. The marks are read
//! and judged by the console's library (`view::marked`), so the app and
//! the console show a node alike and neither names a type.

use serde::Serialize;
use store::{Collection, Key, Record};
use view::marked::{self, Field, Marked};

use crate::navigation::Target;
use crate::read::{apart, connect};

/// One marked type's lines.
#[derive(Serialize)]
pub struct Lines {
    /// The label its schema gives its lines, such as `Time`.
    label: String,
    namespace: String,
    #[serde(rename = "type")]
    r#type: String,
    records: Vec<Lined>,
}

/// One record's line: its name, then each shown field.
#[derive(Serialize)]
pub struct Lined {
    id: String,
    /// What caused it, such as the document it reports on; its own ID where
    /// the node names nothing.
    source: Target,
    shown: Vec<Shown>,
    /// How far along it is, drawn, if its schema marks a progress pair.
    progress: Option<String>,
}

/// A shown field and its value, as the schema marks it.
#[derive(Serialize)]
pub struct Shown {
    field: String,
    /// What to call it: the label its schema gives it, or its name.
    called: String,
    value: String,
    /// Its values one by one, where it holds a list.
    items: Vec<String>,
    /// A yes or no value: the field's name alone says it.
    plain: bool,
    /// Whether the value is the field's good one (true), its bad (false), or neither.
    judged: Option<bool>,
    /// What it counts up toward, if its schema marks a total.
    toward: Option<Toward>,
}

/// The total a field counts up toward, and how far it has come.
#[derive(Serialize)]
pub struct Toward {
    /// The total, read as the field is.
    value: String,
    count: u64,
    total: u64,
}

/// `record` as `marked` shows it: of its fields, those in `fields`.
fn lined(marked: &Marked, fields: &[&Field], record: &Record) -> Lined {
    let read = store::Read::of(&record.spec);
    Lined {
        id: record.key.id.clone(),
        source: Target::read(read.source().unwrap_or(&record.key.id)),
        shown: fields
            .iter()
            .filter_map(|field| {
                let value = value(field, &record.spec)?;
                Some(Shown {
                    field: field.name.clone(),
                    called: field.called().to_owned(),
                    items: read.all(&field.name).map(str::to_owned).collect(),
                    plain: marked::yes_or_no(&value),
                    judged: marked::judged(field, &value),
                    toward: toward(field, &record.spec),
                    value,
                })
            })
            .collect(),
        progress: marked.progressed(&record.spec),
    }
}

fn toward(field: &Field, spec: &[u8]) -> Option<Toward> {
    let (count, total) = field.counted(spec)?;
    let counted = Field {
        name: field.progress.clone()?,
        unit: field.unit.clone(),
        ..Field::default()
    };
    Some(Toward {
        value: value(&counted, spec)?,
        count,
        total,
    })
}

/// Every record of one type, as the console's table of the type shows it.
#[tauri::command]
pub async fn shown(
    node: String,
    namespace: String,
    type_name: String,
) -> Result<Vec<Lined>, String> {
    apart(move || {
        let mut client = connect(&node)?;
        let schema = Key::new(&namespace, &format!("{type_name}.schema"), config::ONLY);
        let marked = client
            .get(&schema)
            .map_err(|err| err.to_string())?
            .and_then(|schema| {
                let text = String::from_utf8_lossy(&schema.spec);
                marked::read(&namespace, &type_name, &text)
            })
            .ok_or_else(|| format!("the node publishes no schema for {type_name}"))?;
        let records = client
            .list(&Collection::new(&namespace, &type_name))
            .map_err(|err| err.to_string())?;
        let columns = marked.columns();
        Ok(records
            .iter()
            .map(|record| lined(&marked, &columns, record))
            .collect())
    })
    .await
}

/// Every line the node's systems ask for, by namespace and type.
#[tauri::command]
pub async fn lines(node: String) -> Result<Vec<Lines>, String> {
    apart(move || {
        let mut client = connect(&node)?;
        let schemas: Vec<Collection> = client
            .types(None)
            .map_err(|err| err.to_string())?
            .into_iter()
            .map(|(collection, _, _)| collection)
            .filter(|c| c.r#type.ends_with(".schema"))
            .collect();
        let mut all = Vec::new();
        for schema in schemas {
            let records = client.list(&schema).map_err(|err| err.to_string())?;
            let Some(record) = records.first() else {
                continue;
            };
            let r#type = schema.r#type.trim_end_matches(".schema");
            let text = String::from_utf8_lossy(&record.spec).into_owned();
            let Some(marked) = marked::read(schema.namespace(), r#type, &text) else {
                continue;
            };
            let Some(label) = marked.line.clone() else {
                continue;
            };
            let records = client
                .list(&Collection::new(&marked.namespace, &marked.r#type))
                .map_err(|err| err.to_string())?;
            let shown: Vec<&Field> = marked.fields.iter().filter(|field| field.shown).collect();
            all.push(Lines {
                label,
                records: records
                    .iter()
                    .map(|record| lined(&marked, &shown, record))
                    .collect(),
                namespace: marked.namespace,
                r#type: marked.r#type,
            });
        }
        all.sort_by(|a, b| (&a.namespace, &a.r#type).cmp(&(&b.namespace, &b.r#type)));
        Ok(all)
    })
    .await
}

/// A field's value in `spec`, as the console reads it: every value of a
/// list joined by commas, bytes as a size, any other unit after the number.
/// The same as view's own `marked::value`, which is private; one line in
/// view would let this go.
fn value(field: &Field, spec: &[u8]) -> Option<String> {
    let read = store::Read::of(spec);
    let values: Vec<&str> = read.all(&field.name).collect();
    if values.is_empty() {
        return None;
    }
    let value = values.join(",");
    Some(match field.unit.as_deref() {
        Some("bytes") => value
            .parse::<u64>()
            .map_or(value.clone(), view::node::bytes),
        Some(unit) => format!("{value} {unit}"),
        None => value,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A schema of a system nobody here knows.
    const VENT: &str = "\
class: state
tab: Garden
label: vent
type: map
fields:
  - name: up
    type: bool
    label: open
    shown: yes
    good: \"true\"
    description: whether it lets air through
  - name: blocked
    type: list
    shown: yes
    bad: \"*\"
    description: what stands in it
  - name: pumped
    type: integer
    shown: yes
    unit: bytes
    progress: room
    description: how much it has moved
  - name: room
    type: integer
    description: how much it can move
";

    fn read(spec: &str) -> serde_json::Value {
        let marked = marked::read("garden", "garden.Vent.v1.state", VENT).unwrap();
        let record = Record {
            key: Key::new("garden", "garden.Vent.v1.state", "north"),
            version: 1,
            spec: spec.as_bytes().to_vec(),
            phase: store::Phase::Active,
            finalizers: Vec::new(),
        };
        serde_json::to_value(lined(&marked, &marked.columns(), &record)).unwrap()
    }

    #[test]
    fn a_record_is_read_as_its_schema_marks_it() {
        let north = read(
            "up: true\nblocked:\n  - leaves\n  - a nest\npumped: 1024\nroom: 4096\nsource: garden.AirPolicy.v1.configuration/day\n",
        );
        assert_eq!(
            north["source"]["address"],
            "garden.AirPolicy.v1.configuration/day"
        );
        // Only what the schema shows, in its order and under its words.
        assert_eq!(
            north["shown"],
            json!([
                { "field": "up", "called": "open", "value": "true", "items": ["true"],
                  "plain": true, "judged": true, "toward": null },
                { "field": "blocked", "called": "blocked", "value": "leaves,a nest", "items": ["leaves", "a nest"],
                  "plain": false, "judged": false, "toward": null },
                { "field": "pumped", "called": "pumped", "value": "1 KiB", "items": ["1024"],
                  "plain": false, "judged": null, "toward": { "value": "4 KiB", "count": 1024, "total": 4096 } },
            ])
        );
    }

    #[test]
    fn a_record_that_says_less_shows_less() {
        // What it was made for is the reader's to see or not: without it, the record stands for itself.
        let north = read("up: false\npumped: 1024\n");
        assert_eq!(north["id"], "north");
        assert_eq!(north["source"]["address"], "north");
        assert_eq!(north["source"]["kind"], "text");
        let shown = north["shown"].as_array().unwrap();
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[0]["judged"], json!(null));
        assert_eq!(shown[1]["toward"], json!(null));
    }
}
