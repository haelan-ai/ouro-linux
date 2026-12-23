// SPDX-License-Identifier: MPL-2.0

//! What each system's own schema says of how its state is shown, so the
//! console names no type: a type marked `line: <label>` gives each of its
//! records a line on the Node tab, under that label; one marked
//! `tab: <name>` gives each a row of a table on a tab of that name. Of its
//! fields, those marked `shown: yes` are shown, in the schema's order;
//! one marked `good: <values>` or `bad: <values>` (commas between, `*`
//! for any) is ✓ or ✗ before its name when it holds one of them, with the
//! value unless it's yes or no (`1`, `true`…); `unit:` says how a value
//! reads (bytes as sizes); `progress:` draws a bar while it counts up.
//! `label:` gives the words to show in place of a field's name, or for one
//! of a type's records.
//!
//! ```text
//! line: Time
//! type: map
//! fields:
//!   - name: synced
//!     shown: yes
//!     good: 1
//!     bad: 0
//!   - name: offset
//!     shown: yes
//!     unit: s
//! ```
//!
//! reads, for `time.Sync.v1.state`, as
//!
//! ```text
//!  Time       default  ✓ synced  offset 0.002891 s
//! ```

use std::collections::BTreeMap;

use config::yaml::{self, Value};
use screen::{Line, Style};
use store::Key;

use crate::{Row, grouped, node};

/// A value longer than this is cut, with `…`.
const LONGEST: usize = 32;
/// A record's name is padded to the longest of its type's, up to this.
const WIDEST: usize = 16;

/// A type a schema marks, and how its records are shown.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Marked {
    pub namespace: String,
    pub r#type: String,
    /// The Node tab's label for its lines, if it has lines.
    pub line: Option<String>,
    /// The tab its table is on, if it has one.
    pub tab: Option<String>,
    /// What one of its records is called, if its schema says.
    pub label: Option<String>,
    /// Its fields, in the schema's order.
    pub fields: Vec<Field>,
}

/// A field, as its type's schema marks it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    /// The words to show in place of its name, if its schema gives any.
    pub label: Option<String>,
    pub shown: bool,
    pub good: Option<String>,
    pub bad: Option<String>,
    pub unit: Option<String>,
    /// The field it counts up toward.
    pub progress: Option<String>,
}

impl Marked {
    /// The fields a table of its records has a column for: those marked
    /// shown, or every one if none is.
    pub fn columns(&self) -> Vec<&Field> {
        let any = self.fields.iter().any(|field| field.shown);
        self.fields
            .iter()
            .filter(|field| field.shown || !any)
            .collect()
    }

    /// How far along a record is, drawn, if a field of it counts up toward
    /// another, such as a model's `bytes` of its `size` (in MiB, where its
    /// unit is bytes). Nothing once the count reaches the total, or either
    /// is gone.
    pub fn progressed(&self, spec: &[u8]) -> Option<String> {
        let field = self.fields.iter().find(|field| field.progress.is_some())?;
        let (done, of) = field.counted(spec)?;
        if of == 0 || done >= of {
            return None;
        }
        let share = done as f64 / of as f64;
        const WIDTH: usize = 20;
        let filled = ((share * WIDTH as f64) as usize).min(WIDTH);
        let bar = format!("{}{}", "█".repeat(filled), "░".repeat(WIDTH - filled));
        let amounts = match field.unit.as_deref() {
            Some("bytes") => format!("{} of {} MiB", grouped(done >> 20), grouped(of >> 20)),
            _ => format!("{} of {}", grouped(done), grouped(of)),
        };
        Some(format!("{bar} {:.0}%  {amounts}", share * 100.0))
    }
}

impl Field {
    /// What a client calls it: its label, or else its name.
    pub fn called(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.name)
    }

    /// How far it has counted in `spec`, and toward what, if its schema
    /// marks a total and both are whole numbers.
    pub fn counted(&self, spec: &[u8]) -> Option<(u64, u64)> {
        let read = |name: &str| crate::field_of(spec, name)?.parse().ok();
        Some((read(&self.name)?, read(self.progress.as_deref()?)?))
    }
}

/// Every type whose published schema marks it `line:` or `tab:`, by
/// namespace and type.
pub fn all(rows: &BTreeMap<Key, Row>) -> Vec<Marked> {
    let mut all: Vec<Marked> = rows
        .values()
        .filter_map(|row| {
            let key = &row.record.key;
            let r#type = key.r#type.strip_suffix(".schema")?;
            let text = String::from_utf8_lossy(&row.record.spec).into_owned();
            let marked = read(key.namespace(), r#type, &text)?;
            (marked.line.is_some() || marked.tab.is_some()).then_some(marked)
        })
        .collect();
    all.sort_by(|a, b| (&a.namespace, &a.r#type).cmp(&(&b.namespace, &b.r#type)));
    all
}

/// The type `namespace`/`type` as its schema `text` marks it.
pub fn read(namespace: &str, r#type: &str, text: &str) -> Option<Marked> {
    let schema = yaml::parse(text).ok()?.into_iter().next()?.1;
    let text_of = |value: &Value, key: &str| value.get(key)?.as_str().map(str::to_owned);
    let fields = match schema.get("fields") {
        Some(Value::List(fields)) => fields
            .iter()
            .filter_map(|field| {
                Some(Field {
                    name: text_of(field, "name")?,
                    label: text_of(field, "label"),
                    shown: text_of(field, "shown").as_deref() == Some("yes"),
                    good: text_of(field, "good"),
                    bad: text_of(field, "bad"),
                    unit: text_of(field, "unit"),
                    progress: text_of(field, "progress"),
                })
            })
            .collect(),
        _ => Vec::new(),
    };
    Some(Marked {
        namespace: namespace.to_owned(),
        r#type: r#type.to_owned(),
        line: text_of(&schema, "line"),
        tab: text_of(&schema, "tab"),
        label: text_of(&schema, "label"),
        fields,
    })
}

/// The tabs the schemas name, in order of their names.
pub fn tabs(rows: &BTreeMap<Key, Row>) -> Vec<String> {
    let mut tabs: Vec<String> = all(rows).into_iter().filter_map(|m| m.tab).collect();
    tabs.sort();
    tabs.dedup();
    tabs
}

/// The records of `marked`'s type, by name.
fn records<'a>(rows: &'a BTreeMap<Key, Row>, marked: &Marked) -> Vec<(&'a str, &'a [u8])> {
    rows.values()
        .map(|row| &row.record)
        .filter(|record| {
            record.key.namespace() == marked.namespace && record.key.r#type == marked.r#type
        })
        .map(|record| (record.key.id.as_str(), record.spec.as_slice()))
        .collect()
}

/// The Node tab's lines from every type marked `line:`: each record's
/// name, then its shown fields.
pub fn node_lines(rows: &BTreeMap<Key, Row>) -> Vec<Line> {
    let mut lines = Vec::new();
    for marked in all(rows) {
        let Some(label) = &marked.line else {
            continue;
        };
        let records = records(rows, &marked);
        let width = records
            .iter()
            .map(|(name, _)| name.chars().count())
            .max()
            .unwrap_or(0)
            .min(WIDEST);
        for (at, (name, spec)) in records.into_iter().enumerate() {
            let mut line = Line::of(
                Style::Dim,
                &format!(" {:<10} ", if at == 0 { label.as_str() } else { "" }),
            );
            line.push(Style::Plain, &format!("{:<width$}", cut(name)));
            for (style, text) in chips(&marked, spec) {
                line.push(Style::Plain, "  ");
                line.push(style, &text);
            }
            if let Some(bar) = marked.progressed(spec) {
                line.push(Style::Plain, "  ");
                line.push(Style::Accent, &bar);
            }
            lines.push(line);
        }
    }
    lines
}

/// The tab `tab`'s lines: a table for each type marked for it, a row for
/// each record, its name first, under what the type calls one unless a
/// column goes by that word too, then a column for each shown field (every
/// field, if none is marked shown).
pub fn table(rows: &BTreeMap<Key, Row>, tab: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    for marked in all(rows) {
        if marked.tab.as_deref() != Some(tab) {
            continue;
        }
        let records = records(rows, &marked);
        let shown = marked.columns();
        // Each cell, styled; the first column is the record's name.
        let cells: Vec<Vec<(Style, String)>> = records
            .iter()
            .map(|(name, spec)| {
                std::iter::once((Style::Plain, cut(name)))
                    .chain(shown.iter().map(|field| cell(field, spec)))
                    .collect()
            })
            .collect();
        let label = marked
            .label
            .as_deref()
            .filter(|label| shown.iter().all(|field| field.called() != *label));
        let head: Vec<&str> = std::iter::once(label.unwrap_or_default())
            .chain(shown.iter().map(|field| field.called()))
            .collect();
        let widths: Vec<usize> = (0..head.len())
            .map(|at| {
                cells
                    .iter()
                    .map(|row| row[at].1.chars().count())
                    .chain([head[at].chars().count()])
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        lines.push(Line::of(Style::Bold, &format!(" {}", marked.r#type)));
        let mut line = Line::default();
        for (at, name) in head.iter().enumerate() {
            line.push(Style::Dim, &format!(" {name:<w$} ", w = widths[at]));
        }
        lines.push(line);
        for (row, (_, spec)) in cells.iter().zip(&records) {
            let mut line = Line::default();
            for (at, (style, text)) in row.iter().enumerate() {
                line.push(*style, &format!(" {text:<w$} ", w = widths[at]));
            }
            if let Some(bar) = marked.progressed(spec) {
                line.push(Style::Accent, &format!(" {bar}"));
            }
            lines.push(line);
        }
        lines.push(Line::default());
    }
    lines
}

/// A record's shown fields, each as a line shows it: `✓ name` or
/// `✗ name` where its value is good or bad, else `name value`.
fn chips(marked: &Marked, spec: &[u8]) -> Vec<(Style, String)> {
    marked
        .fields
        .iter()
        .filter(|field| field.shown)
        .filter_map(|field| {
            let value = value(field, spec)?;
            let named = if yes_or_no(&value) {
                field.called().to_owned()
            } else {
                format!("{} {}", field.called(), cut(&value))
            };
            Some(match judged(field, &value) {
                Some(true) => (Style::Good, format!("✓ {named}")),
                Some(false) => (Style::Bad, format!("✗ {named}")),
                None => (Style::Plain, format!("{} {}", field.called(), cut(&value))),
            })
        })
        .collect()
}

/// A field's cell in a table: its value, marked ✓ or ✗ if it's good or
/// bad.
fn cell(field: &Field, spec: &[u8]) -> (Style, String) {
    let Some(value) = value(field, spec) else {
        return (Style::Dim, String::new());
    };
    match judged(field, &value) {
        Some(true) => (Style::Good, format!("✓ {}", cut(&value))),
        Some(false) => (Style::Bad, format!("✗ {}", cut(&value))),
        None => (Style::Plain, cut(&value)),
    }
}

/// Whether `value` is the field's good value (true), its bad (false), or
/// neither.
pub fn judged(field: &Field, value: &str) -> Option<bool> {
    let holds = |marked: &Option<String>| {
        marked.as_deref().is_some_and(|marked| {
            marked
                .split(',')
                .any(|one| one.trim() == "*" || one.trim() == value)
        })
    };
    if holds(&field.good) {
        Some(true)
    } else if holds(&field.bad) {
        Some(false)
    } else {
        None
    }
}

/// The unit of a field that holds a moment as seconds since the Unix epoch,
/// as `config::schema::UNIX_SECONDS` marks it.
const UNIX_SECONDS: &str = config::schema::UNIX_SECONDS;

/// A field's value in `spec`, every value of a list joined by commas, as
/// its unit says: bytes as a size, a moment as its date and time, any
/// other unit after the number.
fn value(field: &Field, spec: &[u8]) -> Option<String> {
    let values = crate::values(spec, &field.name);
    if values.is_empty() {
        return None;
    }
    let value = values.join(",");
    Some(match field.unit.as_deref() {
        Some("bytes") => value.parse::<u64>().map_or(value.clone(), node::bytes),
        // A moment, as Unix seconds: shown as the date and time it is.
        Some(UNIX_SECONDS) => value.parse::<u64>().map_or(value.clone(), |seconds| {
            store::utc(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
        }),
        Some(unit) => format!("{value} {unit}"),
        None => value,
    })
}

/// Whether `value` only says yes or no, so its ✓ or ✗ says it all.
pub fn yes_or_no(value: &str) -> bool {
    matches!(value, "1" | "0" | "true" | "false" | "yes" | "no")
}

/// `text`, cut to [`LONGEST`] characters with `…`.
fn cut(text: &str) -> String {
    if text.chars().count() <= LONGEST {
        return text.to_owned();
    }
    let kept: String = text.chars().take(LONGEST - 4).collect();
    format!("{kept}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A field's value as a marked line shows it, pinned before the
    /// readers went through the store's reading: every value joined.
    #[test]
    fn a_marked_value_reads_as_it_did() {
        let field = |name: &str, unit: Option<&str>| Field {
            name: name.to_owned(),
            shown: true,
            unit: unit.map(str::to_owned),
            ..Default::default()
        };
        let spec =
            b"up: true\nnameservers:\n  - 1.1.1.1\n  - 8.8.8.8\noffset: 0.5\nsource: kernel\n";
        assert_eq!(value(&field("up", None), spec).as_deref(), Some("true"));
        assert_eq!(
            value(&field("nameservers", None), spec).as_deref(),
            Some("1.1.1.1,8.8.8.8")
        );
        assert_eq!(
            value(&field("offset", Some("s")), spec).as_deref(),
            Some("0.5 s")
        );
        assert_eq!(value(&field("absent", None), spec), None);
    }

    const SYNC: &str = "class: state\nline: Time\ntype: map\nfields:\n  - name: synced\n    type: integer\n    shown: yes\n    good: 1\n    bad: 0\n    description: in step\n  - name: server\n    type: text\n    shown: yes\n    description: the server\n  - name: offset\n    type: text\n    shown: yes\n    unit: s\n    description: how far off\n  - name: stratum\n    type: integer\n    description: how far from a reference clock\n";
    const LINK: &str = "class: state\ntab: Hardware\ntype: map\nfields:\n  - name: up\n    type: text\n    shown: yes\n    good: \"true\"\n    bad: \"false\"\n    description: up\n  - name: mtu\n    type: integer\n    shown: yes\n    description: the largest packet\n  - name: index\n    type: integer\n    description: the kernel's number for it\n";

    fn row(namespace: &str, r#type: &str, id: &str, spec: &str) -> (Key, Row) {
        let key = Key::new(namespace, r#type, id);
        (
            key.clone(),
            Row {
                record: store::Record {
                    key,
                    version: 1,
                    spec: spec.as_bytes().to_vec(),
                    phase: store::Phase::Active,
                    finalizers: Vec::new(),
                },
                changed: None,
            },
        )
    }

    fn texts(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|line| line.text().trim_end().to_owned())
            .collect()
    }

    #[test]
    fn a_type_marked_for_a_line_gets_one_for_each_record() {
        let rows: BTreeMap<Key, Row> = [
            row("time", "time.Sync.v1.state.schema", config::ONLY, SYNC),
            row(
                "time",
                "time.Sync.v1.state",
                "default",
                "synced: 1\nserver: time.cloudflare.com\noffset: 0.002891\nstratum: 3\n",
            ),
            // Unmarked: no line.
            row(
                "network",
                "network.Lease.v1.state.schema",
                config::ONLY,
                "class: state\n",
            ),
            row(
                "network",
                "network.Lease.v1.state",
                "eth4",
                "address: 192.168.1.75\n",
            ),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            texts(&node_lines(&rows)),
            [" Time       default  ✓ synced  server time.cloudflare.com  offset 0.002891 s"]
        );
        // Out of step: ✗, and still no stratum, which isn't shown.
        let (key, row) = row(
            "time",
            "time.Sync.v1.state",
            "default",
            "synced: 0\nserver: time.cloudflare.com\noffset: 4.5\n",
        );
        let mut rows = rows;
        rows.insert(key, row);
        assert_eq!(
            texts(&node_lines(&rows)),
            [" Time       default  ✗ synced  server time.cloudflare.com  offset 4.5 s"]
        );
    }

    #[test]
    fn a_type_marked_for_a_tab_is_a_table_on_it() {
        let rows: BTreeMap<Key, Row> = [
            row(
                "network",
                "network.Link.v1.state.schema",
                config::ONLY,
                LINK,
            ),
            row(
                "network",
                "network.Link.v1.state",
                "eth0",
                "up: false\nmtu: 1500\nindex: 2\n",
            ),
            row(
                "network",
                "network.Link.v1.state",
                "lo",
                "up: true\nmtu: 65536\nindex: 1\n",
            ),
        ]
        .into_iter()
        .collect();
        assert_eq!(tabs(&rows), ["Hardware"]);
        assert_eq!(
            texts(&table(&rows, "Hardware")),
            [
                " network.Link.v1.state",
                "       up       mtu",
                " eth0  ✗ false  1500",
                " lo    ✓ true   65536",
                "",
            ]
        );
        assert!(table(&rows, "Models").is_empty());
        // Nothing marked for a line.
        assert!(node_lines(&rows).is_empty());
    }

    #[test]
    fn a_label_stands_for_a_name() {
        const SYSTEM: &str = "class: state\nline: Vents\ntab: Vents\nlabel: vent\ntype: map\nfields:\n  - name: up\n    type: bool\n    label: open\n    shown: yes\n    good: \"true\"\n    description: whether it lets air through\n  - name: held\n    type: text\n    label: held by\n    shown: yes\n    description: what keeps it so\n";
        let rows: BTreeMap<Key, Row> = [
            row("lab", "lab.Vent.v1.state.schema", config::ONLY, SYSTEM),
            row(
                "lab",
                "lab.Vent.v1.state",
                "north",
                "up: true\nheld: a wedge\n",
            ),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            texts(&node_lines(&rows)),
            [" Vents      north  ✓ open  held by a wedge"]
        );
        assert_eq!(
            texts(&table(&rows, "Vents")),
            [
                " lab.Vent.v1.state",
                " vent   open    held by",
                " north  ✓ true  a wedge",
                "",
            ]
        );
        // A column that goes by the same word is headed by it alone.
        let mut rows = rows;
        let (key, schema) = row(
            "lab",
            "lab.Vent.v1.state.schema",
            config::ONLY,
            &SYSTEM.replace("label: held by", "label: vent"),
        );
        rows.insert(key, schema);
        assert_eq!(
            texts(&table(&rows, "Vents"))[1..3],
            ["        open    vent", " north  ✓ true  a wedge"]
        );
    }

    #[test]
    fn a_table_shows_every_field_where_none_is_marked() {
        let names = |schema: &str| -> Vec<String> {
            let marked = read("network", "network.Link.v1.state", schema).unwrap();
            marked.columns().iter().map(|f| f.name.clone()).collect()
        };
        assert_eq!(names(LINK), ["up", "mtu"]);
        let unmarked = LINK.replace("    shown: yes\n", "");
        assert_eq!(names(&unmarked), ["up", "mtu", "index"]);
    }

    #[test]
    fn a_long_value_is_cut_and_a_list_joined() {
        let field = Field {
            name: "by-id".to_owned(),
            ..Default::default()
        };
        assert_eq!(
            value(&field, b"by-id:\n  - a\n  - b\n").as_deref(),
            Some("a,b")
        );
        assert_eq!(
            cut("sha256:202de082eb545fe571a42aec4f46b1ee0770bb589d3ce697a6b0fef12f2943e2"),
            "sha256:202de082eb545fe571a42…"
        );
    }
}
