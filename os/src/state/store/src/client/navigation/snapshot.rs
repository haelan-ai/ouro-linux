// SPDX-License-Identifier: MPL-2.0

//! A frozen projection. Its input must already be disclosed to one reader,
//! including masks and list positions. It cannot recover omitted records,
//! consult a writer or reconstruct a journal from summaries.

use super::{Direction, Point, Position, Question, Routes, Steps, schema_key};
use crate::{
    Collection, Key, Read,
    client::{Error, Result},
    described, links,
    navigation::{self, Answer},
};
use protocol::client::{Client, Invalid, Located, Page, Source, Summary};
use std::{borrow::Cow, cell::OnceCell, collections::BTreeMap, io, num::NonZeroU32};

/// A capture need not disclose revisions, writers or lifecycle state.
#[derive(Clone)]
pub struct Reading<'a> {
    pub key: Key,
    pub spec: &'a [u8],
}

impl Located for Reading<'_> {
    fn location(&self) -> Cow<'_, Key> {
        Cow::Borrowed(&self.key)
    }
}

struct Snapshot<'a> {
    records: BTreeMap<Key, &'a [u8]>,
    conditions: BTreeMap<Point, &'a [String]>,
    schemas: BTreeMap<Key, OnceCell<Option<Declaration>>>,
}

/// Open only the disclosed records and condition citations in this view.
/// Supply canonical record addresses and namespace/condition names. No
/// unscoped spelling can move a record into a different partition.
pub fn snapshot<'a>(
    records: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    conditions: impl IntoIterator<Item = (&'a str, &'a [String])>,
) -> Client<impl Routes<Item = Reading<'a>, Error = Error> + 'a> {
    let records: BTreeMap<_, _> = records
        .into_iter()
        .filter_map(|(name, spec)| Some((links::key(name)?, spec)))
        .collect();
    let conditions = conditions
        .into_iter()
        .filter_map(|(name, sources)| {
            let (point, _) = links::target(links::condition(name)?)?;
            Some((point, sources))
        })
        .collect();
    // Validate each needed declaration once, even for a reverse lookup
    // with hundreds of citations of the same target.
    let schemas = records
        .keys()
        .filter(|k| k.id == "default" && k.r#type.ends_with(".schema"))
        .map(|k| (k.clone(), OnceCell::new()))
        .collect();
    Client::new(Snapshot {
        records,
        conditions,
        schemas,
    })
}

impl<'a> Source for Snapshot<'a> {
    type Item = Reading<'a>;
    type Error = Error;

    fn lookup(&mut self, key: &Key) -> Result<Option<Self::Item>> {
        Ok(self.records.get(key).map(|spec| Reading {
            key: key.clone(),
            spec,
        }))
    }

    fn scan(
        &mut self,
        c: &Collection,
        after: Option<&str>,
        limit: u32,
    ) -> Result<Page<Self::Item>> {
        let rows = self
            .records
            .iter()
            .filter(|(k, _)| k.is_in(c))
            .map(|(key, spec)| Reading {
                key: key.clone(),
                spec,
            });
        Ok(Page::select(
            rows,
            c,
            after,
            limit,
            Some(crate::PAGE),
            |r| r.spec.len(),
        ))
    }

    fn discover(&mut self, namespace: Option<&str>) -> Result<Vec<Summary>> {
        let mut counts = BTreeMap::new();
        for key in self
            .records
            .keys()
            .filter(|k| namespace.is_none_or(|ns| k.namespace() == ns))
        {
            *counts.entry(key.collection()).or_insert(0) += 1;
        }
        Ok(counts
            .into_iter()
            .map(|(collection, records)| Summary {
                collection,
                records,
                bytes: None,
            })
            .collect())
    }
}

struct Declaration {
    shape: yaml::Value,
    state: bool,
}

impl Declaration {
    fn read(spec: &[u8]) -> Option<Self> {
        let shape = Read::declaration(spec)?;
        let text = std::str::from_utf8(spec).ok()?;
        // A class alone can identify an endpoint. Deriving a typed
        // relationship requires a valid declaration of the fields.
        if shape.get("fields").is_some() {
            described::published(text).ok()?;
        }
        match shape.get("class")?.as_str()? {
            "intent" => Some(Self {
                shape,
                state: false,
            }),
            "state" => {
                // Simulation inputs may be the declaration before the
                // store added its standard source field.
                let shape = described::shape(text).unwrap_or_else(|| {
                    yaml::Value::Map(vec![(
                        "fields".into(),
                        yaml::Value::List(vec![described::source_field()]),
                    )])
                });
                Some(Self { shape, state: true })
            }
            _ => None,
        }
    }
}

impl Snapshot<'_> {
    fn shape(&self, c: &Collection) -> Option<&Declaration> {
        let key = schema_key(c);
        self.schemas
            .get(&key)?
            .get_or_init(|| Declaration::read(self.records[&key]))
            .as_ref()
    }

    fn present(&self, point: &Point) -> bool {
        match point {
            Point::Condition { .. } => self.conditions.contains_key(point),
            Point::Record(k) => {
                self.records.contains_key(k) && self.shape(&k.collection()).is_some()
            }
            Point::Collection(c) => self.shape(c).is_some(),
        }
    }
}

impl Routes for Snapshot<'_> {
    fn schema(&self, c: &Collection) -> Key {
        schema_key(c)
    }

    fn navigate(
        &mut self,
        q: &Question,
        after: Option<Position>,
        limit: NonZeroU32,
    ) -> Result<Steps> {
        let unavailable = || {
            io::Error::new(
                io::ErrorKind::NotFound,
                "this view has no recorded answer to that question",
            )
        };
        let history = q.direction == Direction::History;
        let reverse = history || q.direction == Direction::References;
        // Only a published change can speak about a removed record.
        if history {
            let Point::Record(k) = &q.root else {
                return Err(Invalid::Scope.into());
            };
            self.shape(&k.collection()).ok_or_else(unavailable)?;
        } else if !self.present(&q.root) {
            return Err(unavailable().into());
        }

        let mut answer = Answer::new(q);
        let mut fields = BTreeMap::new();
        for (key, spec) in &self.records {
            if !reverse && !matches!(&q.root, Point::Record(k) if k == key) {
                continue;
            }
            let paths = fields.entry(key.collection()).or_insert_with_key(|c| {
                self.shape(c)
                    .map(|d| navigation::fields(&d.shape, d.state, q.direction))
                    .unwrap_or_default()
            });
            if !paths.is_empty() {
                answer.record(key, spec, paths);
            }
        }
        for (source, citations) in &self.conditions {
            if q.direction == Direction::References || source == &q.root {
                answer.condition(source, citations);
            }
        }
        let mut rows = answer.visible(|target| self.present(target));
        // The store masks links in state and condition reports under
        // the target's read grant. Signed intents retain their original
        // text. A schema alone cannot give an intent a route to values.
        rows.retain(|edge| {
            let Point::Record(source) = &edge.source else {
                return true;
            };
            if self.shape(&source.collection()).is_some_and(|d| d.state) {
                return true;
            }
            match &edge.target {
                Point::Collection(c) => self.records.keys().any(|key| key.is_in(c)),
                Point::Record(k) if history => self.records.contains_key(k),
                _ => true,
            }
        });
        if history && rows.is_empty() {
            return Err(unavailable().into());
        }
        navigation::page(q, rows, after, limit.get())?
            .checked()
            .ok_or_else(|| Invalid::Scope.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::navigation::{Role, follow_from, parse};

    #[test]
    fn a_disclosed_change_can_outlive_a_setting_but_a_schema_cannot_grant_access() {
        let target = "garden.Valve.v1.configuration";
        let declaration = "description: A change.\nfields:\n  - name: setting\n    type: text\n    description: The setting.\n    link: document\n    relation: change";
        let state = format!("class: state\n{declaration}");
        let intent = format!("class: intent\n{declaration}");
        let removed = format!("setting: {target}");
        let records = [
            ("garden.Valve.v1.configuration.schema", "class: intent"),
            ("log.Edit.v1.state.schema", state.as_str()),
            ("log.Edit.v1.state/2", removed.as_str()),
            ("log.Edit.v1.state/10", removed.as_str()),
            ("log.Plan.v1.configuration.schema", intent.as_str()),
            ("log.Plan.v1.configuration/new", removed.as_str()),
        ];
        let root = parse(&format!("document:{target}")).unwrap();
        let mut view = snapshot(records.iter().map(|(k, s)| (*k, s.as_bytes())), []);
        let rows = follow_from(&mut view, Direction::History, &root, None, 4)
            .unwrap()
            .rows;
        assert_eq!(rows.len(), 2);
        for (row, id) in rows.iter().zip(["10", "2"]) {
            assert_eq!(row.role, Role::Change);
            assert_eq!(
                row.source,
                parse(&format!("log.Edit.v1.state/{id}")).unwrap()
            );
            assert_eq!(row.target, root);
        }
        assert!(follow_from(&mut view, Direction::References, &root, None, 4).is_err());
        let mut hidden = snapshot(records[1..].iter().map(|(k, s)| (*k, s.as_bytes())), []);
        assert!(follow_from(&mut hidden, Direction::History, &root, None, 4).is_err());
    }

    #[test]
    fn an_intents_source_is_a_reference_and_cannot_reveal_a_missing_destination() {
        let fields = "description: A note.\nfields:\n  - name: source\n    type: text\n    description: A mention.\n    link: record";
        let intent = format!("class: intent\n{fields}");
        let broken = format!("class: state\n{fields}\n    relation: invented");
        let records = [
            ("garden.Valve.v1.state.schema", "class: state"),
            ("garden.Valve.v1.state/west", "open: yes"),
            ("garden.Note.v1.configuration.schema", intent.as_str()),
            (
                "garden.Note.v1.configuration/one",
                "source: garden.Valve.v1.state/west",
            ),
            (
                "garden.Note.v1.configuration/two",
                "source: garden.Valve.v1.state/hidden",
            ),
            (
                "garden.Note.v1.configuration/three",
                "text: garden.Valve.v1.state/west",
            ),
            ("garden.Bad.v1.state.schema", broken.as_str()),
            (
                "garden.Bad.v1.state/one",
                "source: garden.Valve.v1.state/west",
            ),
            (
                "other/garden.Note.v1.configuration/misplaced",
                "source: garden.Valve.v1.state/west",
            ),
        ];
        let mut view = snapshot(records.iter().map(|(k, s)| (*k, s.as_bytes())), []);
        let mut ask = |direction, at| {
            follow_from(&mut view, direction, &parse(at).unwrap(), None, 4)
                .unwrap()
                .rows
        };
        assert!(ask(Direction::Why, "garden.Note.v1.configuration/one").is_empty());
        assert!(ask(Direction::Links, "garden.Note.v1.configuration/two").is_empty());
        let rows = ask(Direction::References, "garden.Valve.v1.state/west");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].role, Role::Reference);
        assert_eq!(
            rows[0].source,
            parse("garden.Note.v1.configuration/one").unwrap()
        );
    }
}
