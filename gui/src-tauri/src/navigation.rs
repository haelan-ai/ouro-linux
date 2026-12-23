// SPDX-License-Identifier: MPL-2.0

//! A screen can ask one question and open either end of a disclosed link.
//! The node checks both ends with the caller's current permissions. Following
//! a link later is a new read, even when the screen has seen that address.

use crate::read::{Record, apart, connect};
use serde::{Deserialize, Serialize};
use store::client::navigation::{self, Batch, Direction, Edge, Point};

/// The desktop keeps the address the terminal accepts alongside its parts.
/// A citation may name a field. Opening it still asks for the record itself.
#[derive(Serialize)]
pub struct Target {
    address: String,
    kind: &'static str,
    namespace: String,
    type_name: Option<String>,
    id: Option<String>,
    field: Option<String>,
    name: Option<String>,
}

impl From<Point> for Target {
    fn from(point: Point) -> Self {
        let address = navigation::address(&point);
        let (kind, namespace, type_name, id, name) = match point {
            Point::Record(key) => (
                "record",
                key.namespace().to_owned(),
                Some(key.r#type.clone()),
                Some(key.id),
                None,
            ),
            Point::Collection(c) => (
                "every",
                c.namespace().to_owned(),
                Some(c.r#type),
                None,
                None,
            ),
            Point::Condition { namespace, name } => {
                ("condition", namespace, None, None, Some(name))
            }
        };
        Self {
            address,
            kind,
            namespace,
            type_name,
            id,
            field: None,
            name,
        }
    }
}

impl Target {
    /// A condition may also cite plain text. Keep it readable without
    /// turning a word in the explanation into a link.
    pub(crate) fn read(text: &str) -> Self {
        match store::links::any(text).and_then(navigation::target) {
            Some((point, field)) => Self {
                field,
                ..point.into()
            },
            None => Self {
                address: text.to_owned(),
                kind: "text",
                namespace: String::new(),
                type_name: None,
                id: None,
                field: None,
                name: None,
            },
        }
    }
}

/// Every row retains the publisher's direction. A reverse lookup can find a
/// citation of the whole collection that contains the selected record.
#[derive(Serialize)]
pub struct Relation {
    source: Target,
    field: String,
    role: &'static str,
    target: Target,
}

impl From<Edge> for Relation {
    fn from(edge: Edge) -> Self {
        Self {
            source: edge.source.into(),
            field: edge.field,
            role: edge.role.as_str(),
            target: Target {
                field: edge.target_field,
                ..edge.target.into()
            },
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Answer {
    Value {
        record: Option<Record>,
    },
    Page {
        rows: Vec<Relation>,
        next: Option<String>,
    },
}

impl From<Batch> for Answer {
    fn from(batch: Batch) -> Self {
        Self::Page {
            rows: batch.rows.into_iter().map(Into::into).collect(),
            next: batch.next,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Operation {
    Get,
    Describe,
    Links,
    References,
    Members,
    History,
    Why,
}

impl Operation {
    fn direction(&self) -> Option<Direction> {
        match self {
            Self::Get | Self::Describe => None,
            Self::Links => Some(Direction::Links),
            Self::References => Some(Direction::References),
            Self::Members => Some(Direction::Members),
            Self::History => Some(Direction::History),
            Self::Why => Some(Direction::Why),
        }
    }
}

/// Use the same authenticated connection and reader as the terminal.
/// The client verifies the continuation against the exact question.
#[tauri::command]
pub async fn navigate(
    node: String,
    address: String,
    operation: Operation,
    limit: Option<u32>,
    after: Option<String>,
) -> Result<Answer, String> {
    apart(move || {
        let point = navigation::parse(&address)?;
        if let Some(direction) = operation.direction() {
            let size = limit.ok_or("A relationship page needs a limit.")?;
            navigation::validate(&point, direction, after.as_deref(), size)?;
            return navigation::follow(
                &mut connect(&node)?,
                direction,
                &point,
                after.as_deref(),
                size,
            )
            .map(Answer::from);
        }
        if limit.is_some() || after.is_some() {
            return Err("A single record has no pages.".into());
        }
        let describe = matches!(operation, Operation::Describe);
        navigation::validate_read(&point, describe)?;
        let found = navigation::read(&mut connect(&node)?, &point, describe)?;
        Ok(Answer::Value {
            record: found.map(|r| {
                let name = r.key.to_string();
                Record::of(r, name)
            }),
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use navigation::Role;

    #[test]
    fn labels_never_choose_the_address() {
        for (reference, kind) in [
            ("network/resolvable", "condition"),
            ("network.Lookup.v1.telemetry/*", "every"),
            ("network.Link.v1.state/eth0", "record"),
            ("plant.room.Plant.v1.state/row/3", "record"),
        ] {
            let target = Target::read(reference);
            assert_eq!(target.kind, kind);
            let point = navigation::parse(&target.address).unwrap();
            assert_eq!(point, navigation::parse(reference).unwrap());
        }
        assert_eq!(Target::read("kernel").kind, "text");
    }

    #[test]
    fn only_valid_targets_can_be_opened() {
        let citation = Target::read("network.Link.v1.state/eth0#mtu");
        assert_eq!(citation.address, "network.Link.v1.state/eth0");
        assert_eq!(citation.field.as_deref(), Some("mtu"));
        let conflicting = Target::read("disk/network.Link.v1.state/eth0");
        assert_eq!(conflicting.kind, "text");
        assert_eq!(conflicting.type_name, None);
    }

    #[test]
    fn the_screen_can_ask_seven_questions_and_cannot_request_a_write() {
        for (word, direction) in [
            ("get", None),
            ("describe", None),
            ("links", Some(Direction::Links)),
            ("references", Some(Direction::References)),
            ("members", Some(Direction::Members)),
            ("history", Some(Direction::History)),
            ("why", Some(Direction::Why)),
        ] {
            let operation: Operation = serde_json::from_str(&format!(r#""{word}""#)).unwrap();
            assert_eq!(operation.direction(), direction);
        }
        assert!(serde_json::from_str::<Operation>(r#""apply""#).is_err());
    }

    #[test]
    fn a_reverse_lookup_retains_the_writer_and_the_field_it_cited() {
        let page = Answer::from(Batch {
            rows: vec![Edge {
                source: navigation::parse("network/resolvable").unwrap(),
                field: "source".into(),
                role: Role::Cause,
                target: navigation::parse("network.Lookup.v1.telemetry/lab").unwrap(),
                target_field: Some("status".into()),
            }],
            next: Some("resume".into()),
        });
        let json = serde_json::to_value(page).unwrap();
        assert_eq!(json["kind"], "page");
        assert_eq!(json["next"], "resume");
        let row = &json["rows"][0];
        assert_eq!(row["source"]["address"], "network/resolvable");
        assert_eq!(row["field"], "source");
        assert_eq!(row["role"], "cause");
        assert_eq!(row["target"]["field"], "status");
        assert_eq!(row["target"]["id"], "lab");
    }

    #[test]
    fn an_unnamed_document_has_one_specific_record() {
        let point = navigation::parse("document:network.Hostname.v1.configuration").unwrap();
        let target = Target::from(point);
        assert_eq!(target.id.as_deref(), Some("default"));
        assert_eq!(
            navigation::parse(&target.address).unwrap(),
            Point::Record(store::Key::only("network.Hostname.v1.configuration"))
        );
    }
}
