// SPDX-License-Identifier: MPL-2.0

//! Present only the filtered catalog. Neither renderer can consult
//! another authority, the underlying store, or an unfiltered count.
use super::catalog::{Entry, Facet};
use config::yaml::{self, Value};
use std::{collections::BTreeMap, fmt::Write};

fn peer<'a>(visible: &[&'a Entry], item: &Entry) -> Option<&'a Entry> {
    visible
        .iter()
        .copied()
        .find(|row| row.address() == item.related)
}

pub fn agent(visible: &[&Entry]) -> String {
    let items = visible
        .iter()
        .map(|e| {
            let mut fields = Vec::new();
            let mut put =
                |key: &str, value: String| fields.push((key.into(), Value::Scalar(value)));
            put("address", e.address());
            put("operation", e.class.letters()[0].to_string());
            put("type", e.wire.r#type.clone());
            put("writer", e.owner.to_string());
            // An authored description can name its counterpart verbatim.
            // With a partial view publish no relationship or free text.
            if let Some(other) = peer(visible, e) {
                put("related", other.address());
                put("join", "same request ID".into());
                fields.push(("schema".into(), e.schema.clone()));
            }
            Value::Map(fields)
        })
        .collect::<Vec<_>>();
    if items.is_empty() {
        return String::new();
    }
    yaml::render(&Value::List(items))
}

fn text<'a>(node: &'a Value, key: &str) -> &'a str {
    node.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn prose(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace(['\n', '\r'], " ")
        .replace(['|', '`'], " ")
        .replace('[', "\\[")
        .replace(": ", " — ")
        .split("; ")
        .enumerate()
        .map(|(i, clause)| {
            let mut chars = clause.chars();
            match (i, chars.next()) {
                (0, _) | (_, None) => clause.to_owned(),
                (_, Some(first)) => format!("{}{}", first.to_uppercase(), chars.as_str()),
            }
        })
        .collect::<Vec<_>>()
        .join(". ")
}

pub fn reference(visible: &[&Entry]) -> String {
    let mut out = String::from(
        "# Operations\n\nThese are proposed names. Each entry shows the type the node uses today.\n",
    );
    for by_subject in [true, false] {
        let mut groups = BTreeMap::<String, Vec<&Entry>>::new();
        for e in visible {
            let name = if by_subject {
                e.subject()
            } else {
                e.facet.name()
            };
            groups.entry(name.into()).or_default().push(e);
        }
        writeln!(
            out,
            "\n## By {}\n",
            if by_subject { "subject" } else { "facet" }
        )
        .unwrap();
        for (name, items) in groups {
            let links = items
                .iter()
                .map(|e| format!("[`{}`](#{})", e.address(), e.address().replace('.', "-")))
                .collect::<Vec<_>>();
            writeln!(out, "- **{name}** — {}", links.join(", ")).unwrap();
        }
    }
    for e in visible {
        let verb = match e.facet {
            Facet::Check => "Run a check",
            Facet::Action => "Request a change",
            Facet::Result => "Read a result",
        };
        let address = e.address();
        let anchor = address.replace('.', "-");
        let letter = e.class.letters()[0];
        let ty = &e.wire.r#type;
        let kind = store::names::qualified_kind(ty);
        writeln!(out, "\n<a id=\"{anchor}\"></a>\n\n## {address}\n").unwrap();
        writeln!(
            out,
            "{verb} with `{letter}:{kind}`. The node uses `{ty}` and declares writer `{}`.\n",
            e.owner
        )
        .unwrap();
        if e.facet != Facet::Result {
            writeln!(
                out,
                "The node keeps this request for {} seconds.\n",
                text(&e.schema, "lifetime")
            )
            .unwrap();
        }
        let Some(other) = peer(visible, e) else {
            continue;
        };
        let intro = if e.facet == Facet::Result {
            "This result reports"
        } else {
            "The program"
        };
        writeln!(
            out,
            "{intro} {}.\n\nPair with `{}` using the same request ID.\n",
            prose(text(&e.schema, "description")),
            other.address()
        )
        .unwrap();
        if e.facet == Facet::Result {
            writeln!(out,"A missing answer leaves the outcome unknown. Completion reports what the program saw. Recovery requires separate evidence.\n").unwrap();
        }
        if let Some(Value::List(fields)) = e.schema.get("fields") {
            writeln!(out, "| Field | Type | Role | Meaning |\n|---|---|---|---|").unwrap();
            for field in fields {
                let shape = match field.get("choices") {
                    Some(Value::List(choices)) => choices
                        .iter()
                        .filter_map(Value::as_str)
                        .map(prose)
                        .collect::<Vec<_>>()
                        .join(", "),
                    _ if field.get("min").is_some() && field.get("max").is_some() => format!(
                        "{} ({} to {})",
                        prose(text(field, "type")),
                        prose(text(field, "min")),
                        prose(text(field, "max"))
                    ),
                    _ => prose(text(field, "type")),
                };
                let role = match text(field, "required") {
                    "true" => "required",
                    "false" => "optional",
                    _ => text(field, "value"),
                };
                writeln!(
                    out,
                    "| `{}` | {} | {} | {} |",
                    prose(text(field, "name")),
                    shape,
                    prose(role),
                    prose(text(field, "description"))
                )
                .unwrap();
            }
        }
    }
    out
}
