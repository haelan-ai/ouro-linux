// SPDX-License-Identifier: MPL-2.0

//! The guided fix: when an edit takes away what other things come from, or
//! a namespace's config breaks a rule it keeps, a wizard walks through the
//! documents that would put it right, one step each, showing only the
//! fields that matter, filled with what the node has now. The last step
//! reviews it all, and it applies as one batch with the edit.
//!
//! It draws to lines and takes keys, with no terminal or store of its own,
//! so the client on a developer's computer and the console on the node
//! show the same wizard.

use std::collections::{BTreeMap, BTreeSet};

use config::yaml::Value;
use screen::{Key, Line, fit};

/// A walk through the documents an edit needs.
#[derive(Debug, PartialEq, Eq)]
pub struct Wizard {
    /// The edit's own documents, if it has any, applied with the steps'.
    pub text: String,
    /// The rest of the namespaces' config the edit touches, which an apply
    /// has to carry unchanged.
    pub others: String,
    /// What the edit changes, one line each, for the review.
    pub changes: Vec<String>,
    pub steps: Vec<Step>,
    /// The step in view; one past the last is the review.
    pub at: usize,
    /// The field selected in the step.
    pub field: usize,
    /// A value being typed in place, for the selected field.
    pub typing: Option<String>,
}

/// One document to add.
#[derive(Debug, PartialEq, Eq)]
pub struct Step {
    /// Its namespace and type, such as `network` and `network.Address.v1.configuration`.
    pub namespace: String,
    pub r#type: String,
    /// What it stands for, such as `Address eth0:10.0.2.15/24`.
    pub title: String,
    /// Why it is here: where the thing comes from now, or the rule it
    /// keeps, or the reason it was refused.
    pub why: String,
    /// The fields that matter, in order.
    pub fields: Vec<Field>,
    /// The whole document, once edited in full; it then stands for the
    /// fields.
    pub full: Option<String>,
    pub skip: bool,
}

/// A field of a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub key: String,
    /// Its value as typed; a list's items are separated by commas.
    pub value: String,
    pub list: bool,
}

/// What a key asks of the console it runs in.
#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    None,
    /// Open the step's document in the editor.
    Full,
    /// Apply the edit and every step's document.
    Apply,
    /// Leave the wizard, applying nothing.
    Cancel,
}

/// The records of one type in one namespace, as `(id, spec)`, with the
/// spec as the store holds it: `key=value` lines for observed state, YAML
/// for a schema. ouro's console reads them from its watch, the node's
/// own console from the store.
pub trait Read {
    fn list(&mut self, namespace: &str, r#type: &str) -> Vec<(String, String)>;
}

impl<F: FnMut(&str, &str) -> Vec<(String, String)>> Read for F {
    fn list(&mut self, namespace: &str, r#type: &str) -> Vec<(String, String)> {
        self(namespace, r#type)
    }
}

/// The steps to put right the rules `rejections` say were broken, each
/// `<namespace> requires <rule>: <what>`: for each kind a rule's `kinds=`
/// names that `text`, the config being applied, holds none of, a step to
/// add it. What the node has now of that kind, but not from a document of
/// its own, such as the address and route a DHCP lease gave, which turning
/// DHCP off takes away, fills a step each, so keeping it is a matter of
/// saying yes; with nothing to carry, one empty step.
pub fn rule_steps(
    rejections: &[String],
    text: &str,
    catalog: &[store::Collection],
    store: &mut impl Read,
) -> Vec<Step> {
    let held: BTreeSet<String> = config::parse(text)
        .unwrap_or_default()
        .iter()
        .map(config::Document::r#type)
        .collect();
    let mut types = BTreeMap::new();
    for why in rejections {
        let Some((namespace, rest)) = why.split_once(" requires ") else {
            continue;
        };
        let namespace = namespace.rsplit(' ').next().unwrap_or(namespace);
        let rule = rest.split(':').next().unwrap_or(rest);
        let kinds = store
            .list(namespace, &config::rule_type(namespace))
            .into_iter()
            .find(|(id, _)| id == rule)
            .map(|(_, spec)| {
                store::Read::of(spec.as_bytes())
                    .all("kinds")
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        for r#type in kinds.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            if !held.contains(r#type) {
                types
                    .entry((namespace.to_owned(), r#type.to_owned()))
                    .or_insert_with(|| format!("{namespace} requires {rest}"));
            }
        }
    }
    let mut steps = Vec::new();
    for ((namespace, r#type), why) in types {
        let schema = schema(store, &namespace, &r#type);
        let (kind, _) = kind(&r#type);
        // Leave the step empty when a preview would have to guess.
        let observation = store::telemetry::companion(
            &store::Collection::new(&namespace, &r#type),
            catalog,
            |schema| {
                Ok(store
                    .list(&namespace, schema)
                    .into_iter()
                    .find(|(id, _)| id == config::ONLY)
                    .map(|(_, spec)| spec.into_bytes()))
            },
        );
        let source = match observation {
            Ok(Some(ty)) => Some(ty),
            Ok(None) => snapshot_source(catalog, &namespace, &r#type),
            Err(_) => None,
        };
        let carried = source
            .map(|ty| carried(&namespace, &r#type, &store.list(&namespace, ty)))
            .unwrap_or_default();
        if carried.is_empty() {
            steps.extend(Step::from_schema(
                &namespace,
                &r#type,
                format!("a new {kind}"),
                why,
                &schema,
                &[],
                None,
            ));
            continue;
        }
        for Carried { id, fields, from } in carried {
            // A document's name can't hold `/`, which IDs such as
            // `eth0:10.0.2.15/24` do; it is named after the ID.
            let name = id.replace('/', "-");
            steps.extend(Step::from_schema(
                &namespace,
                &r#type,
                format!("{kind} {id}"),
                format!("{why}; the node has it now from {from}"),
                &schema,
                &fields,
                Some(&name),
            ));
        }
    }
    steps
}

/// Older watches can contain a row and its provenance before any
/// observation schema arrives. Only offer a draft from a single
/// visible sibling, and never override even one published schema.
/// `carried` also requires an independent source for every suggestion.
fn snapshot_source<'a>(
    catalog: &'a [store::Collection],
    namespace: &str,
    ty: &str,
) -> Option<&'a str> {
    let mut source = None;
    for candidate in catalog {
        let name = store::names::described(&candidate.r#type);
        if candidate.namespace() != namespace
            || name == ty
            || !store::names::is_type(name)
            || store::names::namespace(name) != namespace
            || store::names::family(name) != store::names::family(ty)
        {
            continue;
        }
        if name != candidate.r#type || source.is_some_and(|prev| prev != name) {
            return None;
        }
        source = Some(name);
    }
    source
}

/// The fields of `namespace`'s `r#type`'s published schema, in order.
fn schema(store: &mut impl Read, namespace: &str, r#type: &str) -> Vec<Value> {
    store
        .list(namespace, &format!("{type}.schema"))
        .into_iter()
        .find(|(id, _)| id == config::ONLY)
        .and_then(|(_, spec)| config::yaml::parse(&spec).ok())
        .and_then(|mut values| (!values.is_empty()).then(|| values.remove(0).1))
        .and_then(|schema| match schema.get("fields") {
            Some(Value::List(fields)) => Some(fields.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Something the node has that config gave through another kind, to keep
/// as a document of its own.
#[derive(Debug, PartialEq, Eq)]
pub struct Carried {
    pub id: String,
    /// Its observed fields, by the schema's names.
    pub fields: Vec<(String, String)>,
    /// What it comes from, by kind and ID, such as `Lease eth0`.
    pub from: String,
}

/// What the node has of `r#type` in `namespace`, from `observed`, its
/// `(id, spec)` state, that config gave but not through a document of its
/// own kind: its ID, its fields, and the kind and ID it comes from, by its
/// `source`. What the kernel made, or a document of the kind keeps, is
/// left out.
pub fn carried(namespace: &str, r#type: &str, observed: &[(String, String)]) -> Vec<Carried> {
    observed
        .iter()
        .filter_map(|(id, spec)| {
            let read = store::Read::of(spec.as_bytes());
            let source = read.source()?;
            if store::links::parts(source)
                .is_some_and(|(ns, ty, _)| ns == namespace && ty == r#type)
            {
                return None;
            }
            let from = store::links::key(source)?;
            let (from_type, from_id) = (from.r#type.as_str(), from.id.as_str());
            // By the schema's names, a list's items each.
            let fields = read.fields();
            Some(Carried {
                id: id.clone(),
                fields,
                from: format!("{} {from_id}", kind(from_type).0),
            })
        })
        .collect()
}

/// A type's kind and version: `network.Link.v1.state` is `Link`, `v1`.
pub fn kind(r#type: &str) -> (&str, &str) {
    store::names::versioned(r#type).map_or((r#type, ""), |(_, name, version, _)| (name, version))
}

impl Step {
    /// A step to add a document of `namespace`'s `r#type`, from the fields
    /// of its schema, published as YAML from `config::schema::render`: the
    /// required ones, and any `observed` has, filled with what it has.
    /// `observed` is the observed state's named values, by the schema's
    /// field names, a list's items each. `name` fills the
    /// `name` field, for a document that keeps something the node has.
    pub fn from_schema(
        namespace: &str,
        r#type: &str,
        title: String,
        why: String,
        schema: &[Value],
        observed: &[(String, String)],
        name: Option<&str>,
    ) -> Option<Self> {
        if schema.is_empty() {
            return None;
        }
        let fields = schema
            .iter()
            .filter_map(|field| {
                let get = |key: &str| field.get(key).and_then(Value::as_str);
                let key = get("name")?;
                let list = get("type") == Some("list");
                let value = match (key, name) {
                    ("name", Some(name)) => name.to_owned(),
                    _ => observed
                        .iter()
                        .filter(|(k, _)| k == key)
                        .map(|(_, v)| v.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                };
                (get("required") == Some("true") || !value.is_empty()).then(|| Field {
                    key: key.to_owned(),
                    value,
                    list,
                })
            })
            .collect();
        Some(Self {
            namespace: namespace.to_owned(),
            r#type: r#type.to_owned(),
            title,
            why,
            fields,
            full: None,
            skip: false,
        })
    }

    /// The step's document as YAML: the fields with values, or the whole
    /// document if it was edited in full.
    pub fn document(&self) -> String {
        if let Some(full) = &self.full {
            return full.clone();
        }
        let spec: Vec<(String, Value)> = self
            .fields
            .iter()
            .filter(|field| !field.value.trim().is_empty())
            .map(|field| {
                let value = if field.list {
                    Value::List(
                        field
                            .value
                            .split(',')
                            .map(|item| Value::Scalar(item.trim().to_owned()))
                            .filter(|item| item.as_str() != Some(""))
                            .collect(),
                    )
                } else {
                    Value::Scalar(field.value.trim().to_owned())
                };
                (field.key.clone(), value)
            })
            .collect();
        config::record_document(&self.r#type, Value::Map(spec))
    }
}

impl Wizard {
    pub fn new(text: String, others: String, changes: Vec<String>, steps: Vec<Step>) -> Self {
        Self {
            text,
            others,
            changes,
            steps,
            at: 0,
            field: 0,
            typing: None,
        }
    }

    /// The edit's documents and every step's that isn't skipped.
    pub fn finished(&self) -> String {
        // A fix started from the applied config has no edit of its own.
        let edit = Some(self.text.trim_end())
            .filter(|text| !text.is_empty())
            .map(|text| text.to_owned() + "\n");
        edit.into_iter()
            .chain(
                self.steps
                    .iter()
                    .filter(|step| !step.skip)
                    .map(Step::document),
            )
            .collect::<Vec<_>>()
            .join("---\n")
    }

    /// What to apply: the rest of the config the edit touches, then what
    /// [`Wizard::finished`] gives.
    pub fn documents(&self) -> String {
        [self.others.trim_end(), self.finished().trim_end()]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n---\n")
            + "\n"
    }

    fn reviewing(&self) -> bool {
        self.at >= self.steps.len()
    }

    /// Takes in one key.
    pub fn press(&mut self, key: Key) -> Asked {
        if let Some(value) = &mut self.typing {
            match key {
                Key::Char(c) => value.push(c),
                Key::Backspace => {
                    value.pop();
                }
                Key::Enter => {
                    let value = self.typing.take().unwrap_or_default();
                    if let Some(field) = self.steps[self.at].fields.get_mut(self.field) {
                        field.value = value;
                    }
                }
                Key::Escape => self.typing = None,
                _ => {}
            }
            return Asked::None;
        }
        if self.reviewing() {
            return match key {
                Key::Enter => Asked::Apply,
                Key::Left | Key::Escape | Key::Backspace => {
                    self.back();
                    Asked::None
                }
                Key::Char('q') => Asked::Cancel,
                _ => Asked::None,
            };
        }
        let fields = self.steps[self.at].fields.len();
        match key {
            Key::Down => self.field = (self.field + 1).min(fields.saturating_sub(1)),
            Key::Up => self.field = self.field.saturating_sub(1),
            Key::Enter if self.steps[self.at].full.is_none() && fields > 0 => {
                self.typing = Some(self.steps[self.at].fields[self.field].value.clone());
            }
            Key::Char('n') | Key::Right => self.next(),
            Key::Char('s') => {
                let step = &mut self.steps[self.at];
                step.skip = !step.skip;
                if step.skip {
                    self.next();
                }
            }
            Key::Left | Key::Escape | Key::Backspace => self.back(),
            Key::Char('e') => return Asked::Full,
            Key::Char('q') => return Asked::Cancel,
            _ => {}
        }
        Asked::None
    }

    fn next(&mut self) {
        self.at = (self.at + 1).min(self.steps.len());
        self.field = 0;
    }

    fn back(&mut self) {
        self.at = self.at.saturating_sub(1);
        self.field = 0;
    }

    /// Takes in the step's document as edited in full.
    pub fn set_full(&mut self, text: String) {
        if let Some(step) = self.steps.get_mut(self.at) {
            step.full = Some(text);
        }
    }

    /// The frame for a window `columns` wide and `rows` high.
    pub fn render(&self, columns: usize, rows: usize) -> Vec<Line> {
        let rule = "─".repeat(columns);
        let total = self.steps.len() + 1;
        let place = |name: &str| {
            let count = format!("step {} of {total}", self.at + 1);
            let gap = columns.saturating_sub(name.chars().count() + count.chars().count());
            format!("{name}{}{count}", " ".repeat(gap.max(1)))
        };
        let mut frame = Vec::new();
        let keys = if self.reviewing() {
            frame.push(Line::new(place("Review")));
            frame.push(Line::new(rule.clone()));
            for change in &self.changes {
                frame.push(Line::new(format!("  change   {change}")));
            }
            for step in &self.steps {
                let what = if step.skip { "skip" } else { "add" };
                frame.push(Line::new(format!("  {what:<6}   {}", step.title)));
            }
            "Enter apply all    Esc back    q cancel".to_owned()
        } else {
            let step = &self.steps[self.at];
            frame.push(Line::new(place(if step.skip {
                "Skipped"
            } else {
                "Add to config"
            })));
            frame.push(Line::new(rule.clone()));
            frame.push(Line::new(match step.why.as_str() {
                "" => step.title.clone(),
                why => format!("{}  ({why})", step.title),
            }));
            frame.push(Line::new(""));
            match &step.full {
                Some(full) => {
                    frame.extend(full.lines().map(|line| Line::new(format!("  {line}"))));
                }
                None => {
                    let width = step
                        .fields
                        .iter()
                        .map(|field| field.key.chars().count())
                        .max()
                        .unwrap_or(0);
                    for (n, field) in step.fields.iter().enumerate() {
                        let marker = if n == self.field { "▸ " } else { "  " };
                        frame.push(Line::new(format!(
                            "{marker}{:width$}   {}",
                            field.key, field.value
                        )));
                    }
                }
            }
            match (&self.typing, step.fields.get(self.field)) {
                (Some(value), Some(field)) => format!("{}: {value}▏", field.key),
                _ => "↑↓ move    Enter change    n next    s skip    e edit in full    Esc back    q cancel"
                    .to_owned(),
            }
        };
        frame.truncate(rows.saturating_sub(2));
        frame.resize(rows.saturating_sub(2), Line::new(""));
        frame.push(Line::new(rule));
        frame.push(Line::new(fit(&keys, columns).trim_end().to_owned()));
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wizard() -> Wizard {
        let text = "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: eth0\n  up: true\n  dhcp: false\n".to_owned();
        let field = |key: &str, value: &str, list| Field {
            key: key.to_owned(),
            value: value.to_owned(),
            list,
        };
        Wizard::new(
            text,
            String::new(),
            vec!["Link eth0   dhcp: true → false".to_owned()],
            vec![
                Step {
                    namespace: "network".to_owned(),
                    r#type: "network.Address.v1.configuration".to_owned(),
                    title: "Address eth0:10.0.2.15/24".to_owned(),
                    why: "now from Lease eth0".to_owned(),
                    fields: vec![
                        field("name", "eth0:10.0.2.15-24", false),
                        field("link", "eth0", false),
                        field("address", "10.0.2.15/24", false),
                    ],
                    full: None,
                    skip: false,
                },
                Step {
                    namespace: "network".to_owned(),
                    r#type: "network.Resolver.v1.configuration".to_owned(),
                    title: "Resolver default".to_owned(),
                    why: "now from Lease eth0".to_owned(),
                    fields: vec![field("nameservers", "10.0.2.3, 1.1.1.1", true)],
                    full: None,
                    skip: false,
                },
            ],
        )
    }

    #[test]
    fn a_step_is_a_document_of_its_fields() {
        let wizard = wizard();
        assert_eq!(
            wizard.steps[0].document(),
            "api:\n  namespace: network\n  kind: Address\n  version: v1\n  facet: configuration\n\
             spec:\n  name: eth0:10.0.2.15-24\n  link: eth0\n  address: 10.0.2.15/24\n"
        );
        assert_eq!(
            config::parse(&wizard.steps[1].document()).unwrap()[0]
                .spec
                .get("nameservers"),
            Some(&Value::List(vec![
                Value::Scalar("10.0.2.3".to_owned()),
                Value::Scalar("1.1.1.1".to_owned()),
            ]))
        );
    }

    #[test]
    fn keys_change_a_field_skip_a_step_and_review() {
        let mut wizard = wizard();
        wizard.press(Key::Down);
        wizard.press(Key::Down);
        wizard.press(Key::Enter);
        for _ in 0.."10.0.2.15/24".len() {
            wizard.press(Key::Backspace);
        }
        for c in "10.0.2.99/24".chars() {
            wizard.press(Key::Char(c));
        }
        assert_eq!(
            wizard.render(60, 12).last().unwrap().text(),
            "address: 10.0.2.99/24▏"
        );
        wizard.press(Key::Enter);
        assert_eq!(wizard.steps[0].fields[2].value, "10.0.2.99/24");

        wizard.press(Key::Char('n'));
        wizard.press(Key::Char('s'));
        assert_eq!(wizard.at, 2);
        let review: Vec<String> = wizard
            .render(60, 10)
            .into_iter()
            .map(|line| line.text().trim_end().to_owned())
            .collect();
        assert_eq!(
            review[..5],
            [
                format!("Review{}step 3 of 3", " ".repeat(43)),
                "─".repeat(60),
                "  change   Link eth0   dhcp: true → false".to_owned(),
                "  add      Address eth0:10.0.2.15/24".to_owned(),
                "  skip     Resolver default".to_owned(),
            ]
        );
        assert_eq!(wizard.press(Key::Enter), Asked::Apply);

        let documents = config::parse(&wizard.finished()).unwrap();
        let kinds: Vec<&str> = documents.iter().map(|d| d.kind.as_str()).collect();
        assert_eq!(kinds, ["Link", "Address"]);
        assert_eq!(
            documents[1].spec.get("address"),
            Some(&Value::Scalar("10.0.2.99/24".to_owned()))
        );
    }

    #[test]
    fn a_step_comes_from_a_schema_and_what_the_node_has() {
        use config::schema::{Field as SchemaField, Shape};
        static ADDRESS: Shape = Shape::Map(&[
            SchemaField {
                name: "name",
                shape: Shape::Text,
                required: true,
                description: "any name",
            },
            SchemaField {
                name: "address",
                shape: Shape::Text,
                required: true,
                description: "the address",
            },
            SchemaField {
                name: "metric",
                shape: Shape::Integer { min: 0, max: 9 },
                required: false,
                description: "the metric",
            },
        ]);
        let Value::Map(rendered) = config::schema::render(&ADDRESS) else {
            panic!("a schema renders as a map");
        };
        let Some((_, Value::List(schema))) = rendered.into_iter().find(|(key, _)| key == "fields")
        else {
            panic!("a map schema has fields");
        };
        let observed = [("address".to_owned(), "10.0.2.15/24".to_owned())];
        let step = Step::from_schema(
            "network",
            "network.Address.v1.configuration",
            "Address eth0:10.0.2.15/24".to_owned(),
            String::new(),
            &schema,
            &observed,
            Some("eth0:10.0.2.15-24"),
        )
        .unwrap();
        let fields: Vec<(&str, &str)> = step
            .fields
            .iter()
            .map(|field| (field.key.as_str(), field.value.as_str()))
            .collect();
        assert_eq!(
            fields,
            [("name", "eth0:10.0.2.15-24"), ("address", "10.0.2.15/24")]
        );
        assert_eq!(kind("network.Address.v1.state"), ("Address", "v1"));
    }

    /// A kind's published schema as a node serves it, and its fields.
    fn served(kind: &config::schema::Kind) -> Vec<Value> {
        let text = format!("class: intent\n{}", kind.published());
        let (_, root) = config::yaml::parse(&text)
            .unwrap()
            .into_iter()
            .next()
            .unwrap();
        match root.get("fields") {
            Some(Value::List(fields)) => fields.clone(),
            _ => panic!("a kind publishes its fields"),
        }
    }

    /// A `link:` line in a kind's published schema changes no step.
    #[test]
    fn a_link_mark_changes_no_step() {
        use config::schema::{Field as SchemaField, Kind, Shape};
        static SPEC: Shape = Shape::Map(&[
            SchemaField {
                name: "name",
                shape: Shape::Text,
                required: true,
                description: "any name",
            },
            SchemaField {
                name: "link",
                shape: Shape::Text,
                required: true,
                description: "its link",
            },
        ]);
        static PLAIN: Kind = Kind::new("lab.Address.v1", "an address", &SPEC);
        static MARKED: Kind = Kind::new("lab.Address.v1", "an address", &SPEC)
            .linked(&[("link", "network.Link.v1.state")]);
        let (plain, marked) = (served(&PLAIN), served(&MARKED));
        assert_ne!(plain, marked, "the mark is published");
        let observed = [("link".to_owned(), "eth0".to_owned())];
        let step = |schema: &[Value]| {
            Step::from_schema(
                "lab",
                "lab.Address.v1",
                String::new(),
                String::new(),
                schema,
                &observed,
                Some("a"),
            )
        };
        assert_eq!(step(&plain), step(&marked));
    }

    #[test]
    fn e_edits_a_step_in_full() {
        let mut wizard = wizard();
        assert_eq!(wizard.press(Key::Char('e')), Asked::Full);
        let full = wizard.steps[0].document().replace("eth0\n", "eth1\n");
        wizard.set_full(full.clone());
        assert_eq!(wizard.steps[0].document(), full);
        assert_eq!(wizard.press(Key::Char('q')), Asked::Cancel);
    }
}

#[cfg(test)]
mod addresses {
    /// What a record's `source` reads as when it's carried, pinned: the
    /// kind and ID it comes from.
    #[test]
    fn a_carried_source_reads_as_it_did() {
        let from = |source: &str| {
            let observed = [(
                "eth0:10.0.2.15/24".to_owned(),
                format!("address: 10.0.2.15/24\nsource: {source}\n"),
            )];
            super::carried("network", "network.Address.v1.configuration", &observed)
                .into_iter()
                .map(|carried| carried.from)
                .collect::<Vec<_>>()
        };
        assert_eq!(from("network.Lease.v1.state/eth0"), ["Lease eth0"]);
        assert_eq!(
            from("config.Expanded.v1/network.Link.v1.configuration/eth0"),
            ["Expanded network.Link.v1.configuration/eth0"]
        );
        assert!(from("kernel").is_empty());
        assert!(from("network.Address.v1.configuration/lan").is_empty());
        assert!(from("network/online").is_empty());
        // Sources no writer makes, which can't be addressed.
        assert!(from("a/b.C.v1/c#d").is_empty());
        assert!(from("a/b.C.v1/*").is_empty());
    }
}
