// SPDX-License-Identifier: MPL-2.0

//! The owner's side: what a plugin that owns a namespace does with
//! proposals, inside its controller.

use std::collections::BTreeMap;

use store::{
    Collection, Key,
    client::{Client, Result},
};

use crate::{
    Document, expression, parse,
    schema::{self, Shape},
    yaml::Value,
};
use store::configuration::{Bindings, CURRENT, Role};

/// A rule an owner holds its namespace's whole config to, whatever the
/// documents: what has to be true once an apply takes, such as "some
/// link has an address". It is judged on the namespace's documents as they
/// would be after the apply, all of them together, so documents that only
/// work together pass together, and no combination has to be foreseen.
pub struct Rule {
    /// A word for it, such as `addressed`.
    pub name: &'static str,
    /// What it requires, in a line.
    pub description: &'static str,
    /// The config types whose documents can satisfy it, such as
    /// `network.Address.v1.configuration`, so a client that finds it broken can offer
    /// those kinds.
    pub kinds: &'static [&'static str],
    /// Whether `documents`, the namespace's whole config after the apply,
    /// expanded, keeps it, given what the node has now: a rule can ask
    /// whether a link is there.
    pub holds: fn(&[Document], &mut Observed) -> bool,
}

/// Observed state as an owner reads it: the spec of the record of a
/// type and ID, such as `network.Link.v1.state` and `eth0`, if it's there.
pub type Observed<'a> = dyn FnMut(&str, &str) -> Option<Vec<u8>> + 'a;

/// An owner's verdict on one document.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// It passes, and this is it, expanded, as the plugin acts on it.
    Accept(Document),
    /// It passes, but an expression reads something that isn't there yet,
    /// so it waits, and the plugin doesn't act on it until it expands: a
    /// lease that this very config asks for, say. The reason says what.
    Hold(String),
    /// It doesn't pass, and why.
    Reject(String),
}

impl Verdict {
    /// The document to act on, if it is accepted.
    pub fn accepted(&self) -> Option<&Document> {
        match self {
            Verdict::Accept(document) => Some(document),
            _ => None,
        }
    }
}

/// The documents a plugin acts on, the ones whose expressions read nothing
/// that is there yet left out; and, if their live values or what the node
/// has now break the owner's checks, why, since they are then the last
/// accepted forms instead.
pub struct Live {
    pub documents: Vec<Document>,
    pub refused: Option<String>,
}

/// One apply's proposals as an owner sees them: how many documents it has
/// in all, and those it has seen, by proposal ID.
type Inputs = BTreeMap<(String, String), Vec<(String, crate::yaml::Value)>>;
type Apply = (usize, Vec<(String, Document)>, Inputs);

/// A verdict, and its fields.
const VERDICT: schema::Described = schema::Described::new(
    Role::Verdict.pattern(),
    "an owner's verdict on one proposed document",
    &[
        schema::Observed {
            name: "verdict",
            shape: schema::Shape::Choice(&["accept", "reject"]),
            nature: schema::Nature::Fact,
            description: "whether the owner takes the document",
        },
        schema::Observed {
            name: "why",
            shape: schema::Shape::Text,
            nature: schema::Nature::Fact,
            description: "why the owner refused it",
        },
    ],
);

/// A verdict's record: `accept`, or `reject` and why.
fn verdict(why: Option<String>) -> store::Written {
    let mut lines = Vec::new();
    match why {
        Some(why) => {
            lines.push((crate::field!(VERDICT, "verdict"), "reject".to_owned()));
            lines.push((crate::field!(VERDICT, "why"), why));
        }
        None => lines.push((crate::field!(VERDICT, "verdict"), "accept".to_owned())),
    }
    VERDICT.write_fields(&lines)
}

/// A rule, and each field it holds.
const RULE: schema::Described = schema::Described::new(
    Role::Rule.pattern(),
    "a rule an owner holds its namespace's config to",
    &[
        schema::Observed {
            name: "description",
            shape: schema::Shape::Text,
            nature: schema::Nature::Fact,
            description: "what the rule requires, in a line",
        },
        schema::Observed {
            name: "kinds",
            shape: schema::Shape::Text,
            nature: schema::Nature::Fact,
            description: "the config types that can satisfy it, separated by commas",
        },
    ],
);

/// Whether a rule holds, and each field it holds.
const RULE_STATE: schema::Described = schema::Described::new(
    Role::RuleState.pattern(),
    "whether a rule holds now, against the config applied and what the node has",
    &[
        schema::Observed {
            name: "holds",
            shape: schema::Shape::Bool,
            nature: schema::Nature::Fact,
            description: "whether it holds",
        },
        schema::Observed {
            name: "why",
            shape: schema::Shape::Text,
            nature: schema::Nature::Fact,
            description: "what it requires, while it doesn't hold",
        },
    ],
);

/// An accepted form, a document.
const ACCEPTED: schema::Described = schema::Described::new(
    Role::Accepted.pattern(),
    "a document with expressions as its owner last accepted it, expanded: what stands when its live values no longer pass; its text is the document, not fields",
    &[],
);

/// The owner of one namespace's config.
pub struct Owner {
    configuration: Bindings,
    namespace: String,
    /// What its namespace is, as it describes it to the store.
    described: schema::Namespace,
    /// The config types it writes, such as `network.Link.v1.configuration`.
    types: Vec<String>,
    /// Each type's schema, in the same order.
    schemas: Vec<&'static Shape>,
    /// The types whose documents, once applied, no apply takes away
    /// (`permanent: yes` in their published schema), such as revocations.
    permanent: Vec<String>,
    /// What each config type publishes as its schema after its class: its
    /// description and its fields, marks and all (`Kind::published`).
    published: Vec<String>,
    /// What the namespace's whole config must keep.
    rules: &'static [Rule],
}

/// The condition every owner sets in its namespace.
const ACCEPTED_CONDITION: schema::Condition = schema::Condition::new(
    "accepted",
    "every document with live values passes as they are now; while one doesn't, it stands as last accepted, and the reason says which",
);

impl Owner {
    /// The owner of `namespace`, with each config type it writes and that
    /// type's schema, which checks every proposal of the type and is
    /// published as `<type>.schema`.
    pub fn new(namespace: &schema::Namespace, kinds: &[schema::Kind]) -> Self {
        Self {
            configuration: CURRENT,
            namespace: namespace.name().to_owned(),
            described: *namespace,
            types: kinds.iter().map(|k| k.r#type().to_owned()).collect(),
            schemas: kinds.iter().map(|k| k.shape()).collect(),
            published: kinds.iter().map(schema::Kind::published).collect(),
            permanent: Vec::new(),
            rules: &[],
        }
    }

    /// Select the image's protocol before connecting to the store.
    pub fn with_configuration(mut self, configuration: Bindings) -> Self {
        self.configuration = configuration;
        self
    }

    fn address(&self, role: Role) -> String {
        self.configuration.address(&self.namespace, role)
    }

    /// The same owner, with `types` permanent: the intake refuses any apply
    /// that would take one of their documents away, by deleting it or by
    /// emptying the namespace, so replaying an old signed apply can't take
    /// one back; and an apply of them alone needs no parent, since it can
    /// only add.
    pub fn permanent(mut self, types: &[&str]) -> Self {
        self.permanent = types.iter().map(|t| (*t).to_owned()).collect();
        self
    }

    /// The same owner, holding its namespace to `rules`, which are also
    /// published, as `<namespace>/<namespace>.Rule.v1/<name>`.
    pub fn with_rules(mut self, rules: &'static [Rule]) -> Self {
        self.rules = rules;
        self
    }

    /// The namespace it owns.
    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// Each config type the owner writes, with its schema.
    pub fn kinds(&self) -> Vec<(&str, &'static Shape)> {
        self.types
            .iter()
            .map(String::as_str)
            .zip(self.schemas.iter().copied())
            .collect()
    }

    /// The first rule `documents`, the namespace's whole config after an
    /// apply, breaks, as a verdict's reason.
    fn broken_rule(&self, documents: &[Document], observed: &mut Observed) -> Option<String> {
        // Rules see exactly this owner's declared settings, including faceted ones.
        let kinds: Vec<Document> = documents
            .iter()
            .filter(|document| self.types.contains(&document.r#type()))
            .cloned()
            .collect();
        self.rules
            .iter()
            .find(|rule| !(rule.holds)(&kinds, &mut *observed))
            .map(|rule| {
                format!(
                    "{} requires {}: {}",
                    self.namespace, rule.name, rule.description
                )
            })
    }

    /// Publishes each rule, by name: what it requires, and the kinds that
    /// can satisfy it, as `description=` and `kinds=<type>,<type>` lines.
    fn publish_rules(&self, store: &mut Client) -> Result<()> {
        for rule in self.rules {
            let key = Key::new(&self.namespace, &self.address(Role::Rule), rule.name);
            // A rule's cause is the owner that holds it: it has no source.
            let spec = RULE.write_fields(&[
                (
                    crate::field!(RULE, "description"),
                    rule.description.to_owned(),
                ),
                (crate::field!(RULE, "kinds"), rule.kinds.join(",")),
            ]);
            match store.get(&key)? {
                None => drop(store.create(key, spec.clone())?),
                Some(existing) if existing.spec != spec.to_bytes() => {
                    drop(store.update(&key, existing.version, spec)?);
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    /// Checks `document` against its type's schema, then with `validate`,
    /// for what a schema can't say, such as one field needing another.
    /// A document with expressions is judged as it expands with what is
    /// observed now; one that reads something not there yet is held.
    fn judge(
        &self,
        document: &Document,
        observed: Option<&mut Observed>,
        validate: &impl Fn(&Document) -> std::result::Result<(), String>,
    ) -> Verdict {
        let expanded = if let Some(observed) = observed
            && expression::has_expressions(&document.spec)
        {
            // An expression that can't be read is wrong; one that reads
            // nothing yet waits.
            if let Err(why) = expression::document_references(document) {
                return Verdict::Reject(why);
            }
            match expression::expand_with(document, store::links::is_type, &mut |reference| {
                let spec = observed(&reference.r#type, &reference.id)?;
                Some(expression::field(&spec, &reference.field))
            }) {
                Ok(expanded) => expanded,
                Err(why) => return Verdict::Hold(why),
            }
        } else {
            document.clone()
        };
        let r#type = expanded.r#type();
        let Some(at) = self.types.iter().position(|t| *t == r#type) else {
            return Verdict::Reject(format!(
                "{} has no kind {} version {}",
                self.namespace, expanded.kind, expanded.version
            ));
        };
        if let Err(why) = schema::check(&expanded.spec, self.schemas[at], "spec")
            .and_then(|()| validate(&expanded))
        {
            // A value an expression gave waits, as one that reads nothing
            // yet does, for what it reads to come right: config saved while
            // it was right must still load at boot. A value written as it
            // stands is wrong, and refused.
            if expression::has_expressions(&document.spec) && from_expression(document, &why) {
                return Verdict::Hold(why);
            }
            return Verdict::Reject(why);
        }
        Verdict::Accept(expanded)
    }

    /// The verdict on each of `documents`, the namespace's whole config
    /// after an apply: each on its own, then those that can act now
    /// against the rules, where a broken rule refuses every one. It needs
    /// no store, so what an owner would decide can be tested anywhere.
    pub fn verdicts(
        &self,
        documents: &[Document],
        observed: &mut Observed,
        validate: impl Fn(&Document) -> std::result::Result<(), String>,
    ) -> Vec<Verdict> {
        self.verdicts_with(documents, observed, None, validate)
    }

    fn verdicts_with(
        &self,
        documents: &[Document],
        observed: &mut Observed,
        mut admitted: Option<&mut Observed>,
        validate: impl Fn(&Document) -> std::result::Result<(), String>,
    ) -> Vec<Verdict> {
        // Empty is unset: each document as its text reads back, every
        // empty text and list left out, so a rule reads it as boot will.
        let documents: Vec<Document> = documents
            .iter()
            .map(|document| {
                let mut document = document.clone();
                leave_out_unset(&mut document.spec);
                document
            })
            .collect();
        let documents = documents.as_slice();
        let verdicts: Vec<Verdict> = documents
            .iter()
            .map(|document| {
                // A rule reads as the owner. An expression in a proposal
                // can only use values admitted for this particular apply.
                match &mut admitted {
                    Some(inputs) => self.judge(document, Some(*inputs), &validate),
                    None => self.judge(document, Some(observed), &validate),
                }
            })
            .collect();
        if verdicts.iter().any(|v| matches!(v, Verdict::Reject(_))) {
            return verdicts;
        }
        let acting: Vec<Document> = verdicts
            .iter()
            .filter_map(Verdict::accepted)
            .cloned()
            .collect();
        match self.broken_rule(&acting, observed) {
            Some(why) => vec![Verdict::Reject(why); documents.len()],
            None => verdicts,
        }
    }

    /// What the plugin acts on, from `documents`, the applied config as
    /// written: each expanded as `expanded` gives it now, judged again as
    /// at an apply, since live values and the node itself change after it.
    /// If they no longer pass, each document's last accepted form, from
    /// `accepted`, stands instead. Documents that read nothing yet are left
    /// out. It needs no store.
    pub fn live(
        &self,
        documents: &[Document],
        expanded: &mut impl FnMut(&Document) -> Option<Document>,
        accepted: &mut impl FnMut(&Document) -> Option<Document>,
        observed: &mut Observed,
        validate: impl Fn(&Document) -> std::result::Result<(), String>,
    ) -> Live {
        // Each document as it expands now, if that passes; else as it was
        // last accepted, or, never accepted, held back.
        let mut refused = None;
        let mut now = Vec::new();
        for document in documents {
            if !expression::has_expressions(&document.spec) {
                now.push(document.clone());
                continue;
            }
            let current = expanded(document);
            if let Some(current) = current {
                match self.judge(&current, None, &validate) {
                    Verdict::Accept(current) => {
                        now.push(current);
                        continue;
                    }
                    Verdict::Hold(why) | Verdict::Reject(why) => {
                        refused.get_or_insert(format!("{}: {why}", document.id()));
                    }
                }
            }
            now.extend(accepted(document));
        }
        // The rules are about the documents together: if these break one,
        // every document with expressions stands as it was last accepted.
        let Some(why) = self.broken_rule(&now, observed) else {
            return Live {
                documents: now,
                refused,
            };
        };
        let last = documents
            .iter()
            .filter_map(|document| {
                if !expression::has_expressions(&document.spec) {
                    return Some(document.clone());
                }
                accepted(document)
            })
            .collect();
        Live {
            documents: last,
            refused: Some(why),
        }
    }

    /// What the owner's controller reads: proposals and expanded
    /// documents, which change as what their expressions read does.
    pub fn inputs(&self) -> Vec<Collection> {
        vec![
            Collection::new(&self.namespace, &self.address(Role::Proposal)),
            Collection::new(&self.namespace, &self.address(Role::Expanded)),
        ]
    }

    /// Each of what [`outputs`](Self::outputs) writes, described: its
    /// verdicts, rules, rules' states and accepted forms.
    pub fn described(&self) -> Vec<(Collection, String)> {
        let ns = &self.namespace;
        [
            (self.address(Role::Verdict), &VERDICT),
            (self.address(Role::Rule), &RULE),
            (self.address(Role::RuleState), &RULE_STATE),
            (self.address(Role::Accepted), &ACCEPTED),
        ]
        .into_iter()
        .map(|(r#type, described)| (Collection::new(ns, &r#type), described.published(&[], &[])))
        .collect()
    }

    /// What the owner's controller writes, its state: its verdicts, which
    /// answer the intake, its rules, their states, and the last
    /// accepted forms of documents with expressions.
    pub fn outputs(&self) -> Vec<Collection> {
        vec![
            Collection::new(&self.namespace, &self.address(Role::Verdict)),
            Collection::new(&self.namespace, &self.address(Role::Rule)),
            Collection::new(&self.namespace, &self.address(Role::Accepted)),
            Collection::new(&self.namespace, &self.address(Role::RuleState)),
        ]
    }

    /// Claims everything the owner writes on `store`: its config types, as
    /// intents kept until replaced, each with the schema the store checks
    /// and publishes for it, and its own state, each type described.
    pub fn claim(&self, store: &mut Client) -> Result<()> {
        for (collection, schema) in self.intents() {
            store.claim_intent(std::slice::from_ref(&collection), &schema)?;
        }
        for (collection, schema) in self.described() {
            store.claim_described(std::slice::from_ref(&collection), &schema)?;
        }
        Ok(())
    }

    /// Its config types, each with the schema it publishes after its class:
    /// intents, which the intake writes once every verdict accepts, and the
    /// owner claims, judges and reads.
    pub fn intents(&self) -> Vec<(Collection, String)> {
        self.types
            .iter()
            .zip(&self.published)
            .map(|(r#type, published)| {
                let permanent = if self.permanent.contains(r#type) {
                    "permanent: yes\n"
                } else {
                    ""
                };
                (
                    Collection::new(&self.namespace, r#type),
                    format!("{permanent}{published}"),
                )
            })
            .collect()
    }

    /// Does the owner's part of every apply: publishes its rules; gives a
    /// verdict on each new proposal for the namespace, from its type's
    /// schema and then `validate`; and removes verdicts whose proposal is
    /// gone. The intake writes the documents once every verdict accepts.
    pub fn run(
        &self,
        store: &mut Client,
        validate: impl Fn(&Document) -> std::result::Result<(), String>,
    ) -> Result<()> {
        // Some owners only judge proposals. Revocations, for instance,
        // take effect without the owner reading the applied documents.
        // Describe the namespace even when documents() never runs.
        self.described.describe(store, &[])?;
        self.publish_rules(store)?;

        // Every proposal, by apply: its ID is `<apply>.<n>.<total>`.
        // As they are: the owner judges sensitive values too.
        let proposals = store.list_sensitive(&Collection::new(
            &self.namespace,
            &self.address(Role::Proposal),
        ))?;
        // What each document's expressions read, as its applier saw it:
        // the owner reads no other namespace to judge it.
        let mut applies: BTreeMap<&str, Apply> = BTreeMap::new();
        let mut emptied: Vec<String> = Vec::new();
        for proposal in &proposals {
            let mut parts = proposal.key.id.split('.');
            let (Some(apply), Some(_), Some(total)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let entry = applies.entry(apply).or_default();
            entry.0 = total.parse().unwrap_or(usize::MAX);
            // Each proposal holds one document, or empties a namespace,
            // then what its expressions read.
            let Ok(proposed) = crate::proposed(&String::from_utf8_lossy(&proposal.spec)) else {
                continue;
            };
            for reference in proposed.references {
                // Each field once: several documents may read it.
                let fields = entry.2.entry((reference.r#type, reference.id)).or_default();
                if !fields.iter().any(|(name, _)| *name == reference.field) {
                    fields.push((reference.field, crate::yaml::Value::Scalar(reference.value)));
                }
            }
            if let Some(document) = proposed.document {
                entry.1.push((proposal.key.id.clone(), document));
            } else if proposed.emptied.as_deref() == Some(self.namespace.as_str()) {
                emptied.push(proposal.key.id.clone());
            }
        }

        // An apply that empties the namespace: the empty config against the
        // rules.
        for id in &emptied {
            let key = Key::new(&self.namespace, &self.address(Role::Verdict), id);
            if store.get(&key)?.is_none() {
                let answer = verdict(self.broken_rule(&[], &mut read(store)));
                store.create(key, answer)?;
            }
        }

        let mut mine = Vec::new();
        for (total, documents, references) in applies.values() {
            let ours: Vec<&(String, Document)> = documents
                .iter()
                .filter(|(_, document)| document.namespace == self.namespace)
                .collect();
            // Judged once the whole apply is in: the rules need all of it.
            let whole = documents.len() == *total;
            let unjudged = ours.iter().any(|(id, _)| {
                let key = Key::new(&self.namespace, &self.address(Role::Verdict), id);
                store.get(&key).ok().flatten().is_none()
            });
            if whole && unjudged {
                // Each document on its own, then the namespace's whole config
                // after the apply, which is these documents, against the rules.
                let documents: Vec<Document> = ours.iter().map(|(_, d)| d.clone()).collect();
                let verdicts = {
                    let mut reading = read(store);
                    let mut seen = |r#type: &str, id: &str| {
                        references
                            .get(&(r#type.to_owned(), id.to_owned()))
                            // As the store keeps a record: YAML.
                            .map(|fields| {
                                crate::yaml::render(&crate::yaml::Value::Map(fields.clone()))
                                    .into_bytes()
                            })
                    };
                    self.verdicts_with(&documents, &mut reading, Some(&mut seen), &validate)
                };
                for ((id, _), verdict) in ours.iter().zip(verdicts) {
                    let answer = match verdict {
                        Verdict::Accept(_) | Verdict::Hold(_) => self::verdict(None),
                        Verdict::Reject(why) => self::verdict(Some(why)),
                    };
                    let key = Key::new(&self.namespace, &self.address(Role::Verdict), id);
                    if store.get(&key)?.is_none() {
                        store.create(key, answer)?;
                    }
                }
            }
            mine.extend(ours.into_iter().cloned());
        }

        let open: Vec<&String> = mine.iter().map(|(id, _)| id).chain(&emptied).collect();
        for verdict in store.list(&Collection::new(
            &self.namespace,
            &self.address(Role::Verdict),
        ))? {
            if !open.contains(&&verdict.key.id) {
                store.delete(&verdict.key, verdict.version)?;
            }
        }
        Ok(())
    }

    /// The namespace's applied config, read from the owner's records,
    /// with expressions expanded: what the plugin acts on. Expanded
    /// documents are judged again, as at an apply; while they pass, they
    /// are kept as each one's last accepted form, as
    /// `<namespace>/<namespace>.Accepted.v1/<document id>`; when they don't, the
    /// last accepted forms stand, and the namespace's `accepted` condition
    /// turns false, saying why.
    pub fn documents(
        &self,
        store: &mut Client,
        validate: impl Fn(&Document) -> std::result::Result<(), String>,
    ) -> Result<Vec<Document>> {
        let mut written = Vec::new();
        for r#type in &self.types {
            // As they are, sensitive values included, for the plugin to
            // apply: its own, and only its own.
            for record in store.list_sensitive(&Collection::new(&self.namespace, r#type))? {
                // This collection came from the owner's own list of settings.
                if let Some(document) = Document::from_record(&self.namespace, r#type, &record.spec)
                {
                    written.push(document);
                }
            }
        }
        let held = |store: &mut Client, key: &Key| -> Option<Document> {
            let record = store.get_sensitive(key).ok().flatten()?;
            let mut parsed = parse(&String::from_utf8_lossy(&record.spec)).ok()?;
            (parsed.len() == 1).then(|| parsed.remove(0))
        };
        // Each read through its own client call, so the closures can share
        // the store one after another.
        let expanded: Vec<Option<Document>> = written
            .iter()
            .map(|document| {
                if !expression::has_expressions(&document.spec) {
                    return None;
                }
                // As config's expansion last expanded it, as its applier
                // sees the node; until it has, the document waits.
                held(
                    store,
                    &Key::new(
                        &self.namespace,
                        &self.address(Role::Expanded),
                        &document.id(),
                    ),
                )
            })
            .collect();
        let accepted: Vec<Option<Document>> = written
            .iter()
            .map(|document| {
                held(
                    store,
                    &Key::new(
                        &self.namespace,
                        &self.address(Role::Accepted),
                        &document.id(),
                    ),
                )
            })
            .collect();
        let at = |document: &Document| written.iter().position(|w| w.id() == document.id());
        let live = self.live(
            &written,
            &mut |document| at(document).and_then(|n| expanded[n].clone()),
            &mut |document| at(document).and_then(|n| accepted[n].clone()),
            &mut read(store),
            validate,
        );

        // Each document as it is acted on is its last accepted form: those
        // that pass now, and those that stand as they last did.
        {
            let keep: Vec<(String, String)> = live
                .documents
                .iter()
                .filter(|document| {
                    written
                        .iter()
                        .any(|w| w.id() == document.id() && expression::has_expressions(&w.spec))
                })
                .map(|document| (document.id(), document.to_string()))
                .collect();
            for old in store.list_sensitive(&Collection::new(
                &self.namespace,
                &self.address(Role::Accepted),
            ))? {
                let wanted = written.iter().any(|w| w.id() == old.key.id);
                if !wanted {
                    store.delete(&old.key, old.version)?;
                }
            }
            for (id, text) in keep {
                let key = Key::new(&self.namespace, &self.address(Role::Accepted), &id);
                match store.get_sensitive(&key)? {
                    None => drop(store.create(key, store::door::text(text))?),
                    Some(old) if old.spec != text.as_bytes() => {
                        drop(store.update(&key, old.version, store::door::text(text))?);
                    }
                    Some(_) => {}
                }
            }
        }
        let why = live.refused.as_deref().unwrap_or_default();
        self.described.describe(store, &[ACCEPTED_CONDITION])?;
        // Judged from its documents' last accepted forms.
        let accepted = [Collection::of(&self.address(Role::Accepted)).every()];
        store.set_condition_from(
            &self.namespace,
            ACCEPTED_CONDITION.name(),
            live.refused.is_none(),
            why,
            &accepted,
        )?;

        self.judge_rules(store, &live.documents)?;
        Ok(live.documents)
    }

    /// Publishes whether each rule holds now for `documents`, the config
    /// the plugin acts on, as `<namespace>/<namespace>.Rule.v1.state/<name>`,
    /// for clients to show and help fix. [`Owner::documents`] does it; a
    /// plugin whose rules read the state it publishes itself does it again
    /// once that state is out.
    pub fn judge_rules(&self, store: &mut Client, documents: &[Document]) -> Result<()> {
        for rule in self.rules {
            let holds = (rule.holds)(documents, &mut read(store));
            let mut lines = vec![(crate::field!(RULE_STATE, "holds"), holds.to_string())];
            if !holds {
                lines.push((
                    crate::field!(RULE_STATE, "why"),
                    rule.description.to_owned(),
                ));
            }
            let spec = RULE_STATE.write(
                &lines,
                &Key::of(&self.address(Role::Rule), rule.name).to_string(),
            );
            let key = Key::new(&self.namespace, &self.address(Role::RuleState), rule.name);
            match store.get(&key)? {
                None => drop(store.create(key, spec.clone())?),
                Some(old) if old.spec != spec.to_bytes() => {
                    drop(store.update(&key, old.version, spec)?);
                }
                Some(_) => {}
            }
        }
        Ok(())
    }
}

/// Whether `why`, a schema's or `validate`'s reason, is about a value in
/// `document` that an expression gives: its path, such as
/// `spec.routes[1].via`, leads to a value holding one.
fn from_expression(document: &Document, why: &str) -> bool {
    let path = why.split([':', ' ']).next().unwrap_or_default();
    let mut at = &document.spec;
    for step in path.split('.').skip(1) {
        let (name, index) = match step.split_once('[') {
            Some((name, rest)) => (name, rest.trim_end_matches(']').parse::<usize>().ok()),
            None => (step, None),
        };
        let Some(next) = at.get(name) else {
            return false;
        };
        at = match (next, index) {
            (Value::List(items), Some(n)) => match items.get(n) {
                Some(item) => item,
                None => return false,
            },
            (next, None) => next,
            _ => return false,
        };
    }
    path.starts_with("spec.") && expression::has_expressions(at)
}

/// Observed state read from the store, as rules and expressions read it.
/// `value` with every empty text and list a map holds left out, at any
/// depth: unset, as YAML reads a bare key.
fn leave_out_unset(value: &mut crate::yaml::Value) {
    match value {
        crate::yaml::Value::Map(entries) => {
            entries.retain(|(_, v)| !crate::yaml::shape::unset(v));
            entries.iter_mut().for_each(|(_, v)| leave_out_unset(v));
        }
        crate::yaml::Value::List(items) => items.iter_mut().for_each(leave_out_unset),
        crate::yaml::Value::Scalar(_) => {}
    }
}

fn read(store: &mut Client) -> impl FnMut(&str, &str) -> Option<Vec<u8>> + '_ {
    |r#type, id| {
        let namespace = store::names::namespace(r#type);
        let key = Key::new(namespace, r#type, id);
        store.get(&key).ok().flatten().map(|record| record.spec)
    }
}

#[test]
fn rules_follow_declared_settings_including_facets() {
    const SETTING: &str = "lab.remote.Lamp.v1.configuration";
    let owner = Owner::new(
        &schema::Namespace::new("lab.remote", "lights"),
        &[schema::Kind::new(
            SETTING,
            "the light to turn on",
            &Shape::Map(&[]),
        )],
    )
    .with_rules(&[Rule {
        name: "lit",
        description: "exactly one setting",
        kinds: &[SETTING],
        holds: |documents, _| documents.len() == 1 && documents[0].r#type() == SETTING,
    }]);
    let bare = Document::from_record("lab.remote", "lab.remote.Lamp.v1", b"").unwrap();
    let setting = Document::from_record("lab.remote", SETTING, b"").unwrap();
    assert!(
        owner
            .broken_rule(std::slice::from_ref(&bare), &mut |_, _| None)
            .is_some()
    );
    assert!(
        owner
            .broken_rule(&[bare, setting], &mut |_, _| None)
            .is_none()
    );
}
