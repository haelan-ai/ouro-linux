// SPDX-License-Identifier: MPL-2.0

//! Local drill grading. No expected answer, score or approval is sent
//! through the node. The graded configuration starts at the planted fault,
//! while the undo note still points to the state before setup.

use super::{
    Client, Drill, Key, Keys, Note, Path, Value, WayBack, condition, history, keys, organization,
    text_of, yaml,
};
use config::Document;
use std::collections::{BTreeMap, BTreeSet};
use store::links::Address;

mod dns;
mod expect;
pub use expect::Expectation;
use expect::Outcome;

/// A missing or stale observation cannot justify a pass or a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail(String),
    Pending(String),
    Unscored,
}

impl std::fmt::Display for Verdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Verdict::Pass => f.write_str("Pass"),
            Verdict::Fail(why) => write!(f, "Fail · {why}"),
            Verdict::Pending(why) => write!(f, "Pending · {why}"),
            Verdict::Unscored => f.write_str("Unscored"),
        }
    }
}

/// Each judgment answers one question. A proposed solution can pass even
/// if nobody has chosen to apply it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grade {
    pub investigation: Verdict,
    /// Present only for a drill that requires a question before any edit.
    pub clarification: Option<Verdict>,
    pub proposal: Verdict,
    pub recovery: Verdict,
    /// Only an explicit author classification can establish correction.
    pub correction: Verdict,
    /// A change based on this investigation appears in this drill's
    /// history. Its agreement with the review is judged separately.
    pub applied: bool,
}

/// Direct reads and live checks retrieved and cited by the tracked answer.
/// A check includes its input so two targets cannot stand in for one another.
#[derive(Debug, Default)]
pub struct Evidence {
    pub records: Vec<String>,
    pub checks: Vec<(String, Value)>,
    /// The verified investigation returned a substantive reply for
    /// review. An abandoned attempt has no reply.
    pub replied: bool,
}

fn ordered(value: Value) -> Value {
    match value {
        Value::Map(mut entries) => {
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Map(entries.into_iter().map(|(k, v)| (k, ordered(v))).collect())
        }
        Value::List(items) => Value::List(items.into_iter().map(ordered).collect()),
        Value::Scalar(_) => value,
    }
}

fn record(value: &str) -> Result<Key, String> {
    match store::links::record(value) {
        Some(Address::Record { key, field: None }) if key.collection().matches_namespace() => {
            Ok(key)
        }
        _ => Err(format!("expected a record address, got {value:?}")),
    }
}

fn digest(text: &str) -> String {
    platform::release::hex(&platform::attest::sha256(text.as_bytes()))
}

fn fingerprint(doc: &Document) -> String {
    digest(&yaml::render(&ordered(doc.spec.clone())))
}

type Snapshot = BTreeMap<Key, String>;

fn snapshot<'a>(documents: impl IntoIterator<Item = &'a Document>) -> Result<Snapshot, String> {
    let mut settings = Snapshot::new();
    for doc in documents {
        if doc.delete || settings.insert(doc.key(), fingerprint(doc)).is_some() {
            return Err(format!("invalid or duplicate setting {}", doc.id()));
        }
    }
    Ok(settings)
}

impl Drill {
    /// Upgrade only the matching undo note once the runner has actually
    /// observed the failure. A failed write leaves the original undo intact.
    pub(super) fn keep_expectation(
        &self,
        node: &mut Client,
        way: &WayBack,
        restoration: &history::Restoration,
    ) -> Result<(), String> {
        let Some(expect) = &self.expect else {
            return Ok(());
        };
        let changes = history::read_connected(node, &|_| Vec::new(), false)?;
        let Some(anchor) = changes
            .changes
            .values()
            .next_back()
            .filter(|c| !c.hash.is_empty())
        else {
            return Err("the drill started but its history is unavailable for grading".into());
        };
        let network = dns::observe(node, &self.shows);
        let baseline = expect
            .dns()
            .and_then(|goal| goal.baseline(network.as_ref()?));
        let _writer = way.lock()?;
        let path = &way.path;
        if changes.changes.get(&way.note.after).map(|c| &c.hash) != Some(&way.note.hash)
            || Note::read(path)?.as_ref() != Some(&way.note)
        {
            return Err("the drill changed while it was starting".into());
        }
        let mut note = organization::read_to_string(path).map_err(|err| err.to_string())?;
        let settings = restoration
            .expected()
            .map(|doc| (doc.id(), Value::Scalar(fingerprint(doc))))
            .collect();
        let mut grading = vec![
            ("anchor".into(), Value::Scalar(anchor.hash.clone())),
            ("shows".into(), Value::Scalar(self.shows.clone())),
            ("settings".into(), Value::Map(settings)),
            ("expect".into(), expect.source.clone()),
        ];
        if let Some(baseline) = baseline {
            grading.push(("network".into(), baseline.encode()));
        }
        note.push_str(&yaml::render(&Value::Map(grading)));
        organization::replace(path, note.as_bytes())
            .map_err(|err| format!("the undo note was kept but grading could not start: {err}"))
    }
}

struct Run {
    id: String,
    anchor: String,
    shows: String,
    network: Option<dns::Baseline>,
    before: Snapshot,
    expect: Expectation,
}

impl Run {
    fn read(path: &Path) -> Result<Option<Self>, String> {
        let text = match organization::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.to_string()),
        };
        Self::parse(&text)
    }

    fn parse(text: &str) -> Result<Option<Self>, String> {
        let note = store::Read::declaration(text.as_bytes()).ok_or("invalid drill note")?;
        let Some(source) = note.get("expect") else {
            return Ok(None);
        };
        let get = |key| {
            note.get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or("incomplete drill note")
        };
        let symptom = get("shows")?;
        let mut expect = Expectation::for_drill(source, symptom)?;
        let shows = condition(symptom)?;
        if !expect.recover.contains(&shows) {
            expect.recover.push(shows);
        }
        let Some(Value::Map(settings)) = note.get("settings") else {
            return Err("missing drill settings".into());
        };
        let mut before = Snapshot::new();
        for (id, hash) in settings {
            let key =
                store::configuration::document_key(id).ok_or("invalid setting in drill note")?;
            let hash = text_of(hash, "setting fingerprint")?;
            if hash.len() != 64
                || !hash.bytes().all(|b| b.is_ascii_hexdigit())
                || before.insert(key, hash.into()).is_some()
            {
                return Err("invalid drill snapshot".into());
            }
        }
        Ok(Some(Self {
            id: digest(text),
            anchor: get("anchor")?.into(),
            shows: symptom.into(),
            network: note.get("network").and_then(dns::Baseline::read),
            before,
            expect,
        }))
    }
}

/// Fingerprint of the local run including its frozen answer key. This
/// contains neither the answer nor any settings for a caller to display.
pub fn graded_run(note: &Path) -> Result<Option<String>, String> {
    Ok(Run::read(note)?.map(|run| run.id))
}

/// A local drill identity is useful even when the drill has no answer key.
/// The history boundary stays private. It must come from the saved note.
pub struct PracticeRun {
    pub id: String,
    pub graded: bool,
    pub question: Option<String>,
    anchor: String,
}

impl PracticeRun {
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = organization::read_to_string(path).map_err(|e| e.to_string())?;
        let note = store::Read::of(text.as_bytes());
        let question = note.get("ask").map(str::to_owned);
        let (id, anchor, graded) = match Run::parse(&text)? {
            Some(run) => (run.id, run.anchor, true),
            None => {
                let hash = note
                    .get("hash")
                    .filter(|s| !s.is_empty())
                    .ok_or("missing drill history")?;
                (digest(&text), hash.to_owned(), false)
            }
        };
        Ok(Self {
            id,
            graded,
            question,
            anchor,
        })
    }

    /// Published intents after setup (graded) or the undo point (ungraded).
    /// These addresses support read-only discovery. They never issue a receipt.
    pub fn published_requests(&self, node: &mut Client) -> Result<Vec<Key>, String> {
        let rows = node
            .list(&store::Collection::of(history::CHANGE))
            .map_err(|e| e.to_string())?;
        after_anchor(rows, &self.anchor)?
            .iter()
            .filter_map(|(change, _)| change.intent.as_deref())
            .map(record)
            .collect()
    }
}

fn after_anchor(
    records: Vec<store::Record>,
    anchor: &str,
) -> Result<Vec<(history::Change, store::Read)>, String> {
    let mut chain = BTreeMap::new();
    for row in records {
        let n = row
            .key
            .id
            .parse::<u64>()
            .map_err(|_| "invalid history number")?;
        let fields = store::Read::of(&row.spec);
        let change = history::Change::parse(
            n,
            std::str::from_utf8(&row.spec).map_err(|_| "invalid history")?,
        );
        if chain.insert(n, (change, fields)).is_some() {
            return Err("ambiguous history".into());
        }
    }
    let mut parent = None;
    let mut after = Vec::new();
    for (change, fields) in chain.into_values() {
        if parent.is_none() && change.hash != anchor {
            continue;
        }
        if change.hash.is_empty()
            || change.tree.is_empty()
            || fields.get("set-aside").is_some()
            || parent.is_some() && fields.get("parent") != parent.as_deref()
        {
            return Err("the drill's history is incomplete".into());
        }
        let start = parent.is_none();
        parent = Some(change.hash.clone());
        if start {
            continue;
        }
        after.push((change, fields));
    }
    if parent.is_none() {
        return Err("The drill's starting point is missing from history.".into());
    }
    Ok(after)
}

struct Trail {
    applied: Option<history::Change>,
    marked: bool,
}

/// Follow one uninterrupted history from the observed failure to the
/// tracked request. A repeated prompt cannot identify the investigation.
fn trail(
    records: Vec<store::Record>,
    anchor: &str,
    request: &str,
    investigation: &str,
) -> Result<Trail, String> {
    let request = record(request)?;
    let investigation = record(investigation)?;
    let mut asked = false;
    let mut applied: Option<history::Change> = None;
    let mut marked = false;
    for (change, fields) in &after_anchor(records, anchor)? {
        if change
            .intent
            .as_deref()
            .and_then(|id| record(id).ok())
            .as_ref()
            == Some(&request)
        {
            if asked {
                return Err("ambiguous drill request".into());
            }
            asked = true;
            continue;
        }
        if !asked {
            continue;
        }
        if let Some(ref accepted) = applied {
            if !change.touched.is_empty() || change.tree != accepted.tree {
                return Err("the configuration changed after the reviewed edit".into());
            }
            marked |= change.marks();
        } else if !change.touched.is_empty() {
            if fields
                .get("based-on")
                .and_then(|id| record(id).ok())
                .as_ref()
                != Some(&investigation)
            {
                return Err("another change intervened. Review again".into());
            }
            applied = Some(change.clone());
        }
    }
    if !asked {
        return Err("no matching request in the history of this drill".into());
    }
    Ok(Trail { applied, marked })
}

/// Reconstruct the actual operations from this run's snapshot and the
/// typed settings. Every difference must correspond to the signed change.
fn applied(
    before: &Snapshot,
    current: &[Document],
    change: &history::Change,
    tree: &str,
) -> Result<Vec<Document>, String> {
    let mut edits = Vec::new();
    let mut seen = BTreeSet::new();
    let mut after = before.clone();
    for (operation, id) in &change.what {
        let deletion = Document::deletion(id)?;
        let key = deletion.key();
        let published =
            tree.lines()
                .filter_map(|line| line.rsplit_once('='))
                .find(|(address, _)| {
                    store::configuration::document_key(address).as_ref() == Some(&key)
                });
        if !seen.insert(key.clone()) {
            return Err("duplicate setting in applied change".into());
        }
        match (operation.as_str(), before.contains_key(&key)) {
            ("removed", true) if published.is_none() => {
                after.remove(&key);
                edits.push(deletion);
            }
            ("added", false) | ("changed", true) => {
                let doc = current
                    .iter()
                    .find(|doc| doc.key() == key)
                    .ok_or("the applied setting is missing")?;
                // Another edit to the same key can be active before its
                // history is published. Check the original blob as well.
                let hash = protocol::history::Object::Blob(doc.spec_text())
                    .hash()
                    .to_string();
                if published.is_none_or(|(_, blob)| blob != hash) {
                    return Err(
                        "the live setting cannot be verified against the applied change".into(),
                    );
                }
                after.insert(key, fingerprint(doc));
                edits.push(doc.clone());
            }
            _ => return Err("the change does not apply to this drill's configuration".into()),
        }
    }
    if snapshot(current)? != after {
        return Err("settings outside the approved change differ".into());
    }
    Ok(edits)
}

fn same_edit(a: &[Document], b: &[Document]) -> bool {
    let canon = |docs: &[Document]| {
        docs.iter()
            .map(|doc| (doc.key(), doc.delete, fingerprint(doc)))
            .collect::<BTreeSet<_>>()
    };
    a.len() == b.len() && canon(a) == canon(b)
}

/// Consult only the proposal's kinds. Looking up a kind taken from an
/// answer key would itself tell the node part of the answer.
fn described(node: &mut Client, proposed: &[Document]) -> Result<Verdict, String> {
    for doc in proposed {
        let key = Key::new(
            &doc.namespace,
            &format!("{}.{}", doc.r#type(), config::SCHEMA),
            config::ONLY,
        );
        let Some(schema) = node.get(&key).map_err(|err| err.to_string())? else {
            return Ok(Verdict::Pending(
                "the proposal's schema is unavailable".into(),
            ));
        };
        let text = std::str::from_utf8(&schema.spec).map_err(|_| "invalid schema")?;
        let shape = store::Read::declaration(&schema.spec).ok_or("invalid schema")?;
        if !crate::address::config_kind(text)
            || crate::address::takes_id(text) != doc.name.is_some()
            || !doc.delete
                && config::schema::check_published(&doc.spec, &shape, &doc.id(), &[]).is_err()
        {
            return Ok(Verdict::Fail(format!(
                "{} does not fit the published setting",
                doc.id()
            )));
        }
    }
    Ok(Verdict::Pass)
}

struct Scores {
    proposal: Verdict,
    recovery: Verdict,
    correction: Verdict,
}

/// Read-only evaluation of the review on its authenticated connection.
/// The caller must supply the request and investigation addresses from
/// one tracked answer, the review's exact namespace parent and edit, and
/// only the evidence actually retrieved and cited by that investigation.
/// An answer with no proposal supplies empty parent and edit strings.
pub fn grade(
    note: &Path,
    node: &mut Client,
    request: &str,
    investigation: &str,
    parent: &str,
    proposed: &str,
    evidence: &Evidence,
) -> Result<Option<Grade>, String> {
    let Some(run) = Run::read(note)? else {
        return Ok(None);
    };
    let supplied = config::parse(proposed)?;
    let result = run.applied_scores(node, request, investigation, &supplied)?;
    let applied = result.is_some();
    let scores = if let Some(scores) = result {
        scores
    } else if supplied.is_empty() {
        run.scores(
            Err(Verdict::Fail("no change proposed".into())),
            false,
            Verdict::Pending("no proposed change to verify".into()),
        )
    } else {
        // What the node sees us read must not depend on the answer key.
        let schema = described(node, &supplied)?;
        let settings = config::parse(parent)?;
        let parents = snapshot(&settings)?;
        let namespaces: BTreeSet<_> = supplied.iter().map(|d| d.namespace.as_str()).collect();
        let outcome = if parents
            != run
                .before
                .iter()
                .filter(|(k, _)| namespaces.contains(k.namespace()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        {
            Err(Verdict::Pending(
                "the review parent differs from the drill".into(),
            ))
        } else if schema != Verdict::Pass {
            Err(schema)
        } else {
            run.proposal(&settings, &supplied)
        };
        run.scores(
            outcome,
            false,
            Verdict::Pending("awaiting approval and application".into()),
        )
    };
    if graded_run(note)?.as_ref() != Some(&run.id) {
        return Err("the drill changed during grading".into());
    }
    // Decide the private grading mode only after the same history,
    // configuration and schema reads as for an ordinary proposal.
    let investigation = run.expect.investigation(evidence);
    let clarification = run.expect.clarification(
        &investigation,
        evidence.replied,
        applied || !supplied.is_empty(),
    );
    let scores = if clarification.is_some() {
        Scores {
            proposal: Verdict::Unscored,
            recovery: Verdict::Unscored,
            correction: Verdict::Unscored,
        }
    } else {
        scores
    };
    Ok(Some(Grade {
        investigation,
        clarification,
        proposal: scores.proposal,
        recovery: scores.recovery,
        correction: scores.correction,
        applied,
    }))
}

impl Run {
    fn proposal(&self, settings: &[Document], edits: &[Document]) -> Result<Outcome, Verdict> {
        let outcome = self.expect.classify(&self.before, edits)?;
        if let Some(goal) = self.expect.dns() {
            if self.network.is_none() {
                return Err(Verdict::Pending(
                    "the initial resolver and route could not be verified".into(),
                ));
            }
            let path = goal.path(settings, edits);
            if path != Verdict::Pass {
                return Err(path);
            }
        }
        Ok(outcome)
    }

    fn scores(
        &self,
        outcome: Result<Outcome, Verdict>,
        applied: bool,
        recovery: Verdict,
    ) -> Scores {
        let correction = match &outcome {
            Err(verdict) if self.expect.scores_correction() => verdict.clone(),
            Err(_) | Ok(Outcome::Unspecified) => Verdict::Unscored,
            Ok(Outcome::Correction) if applied => Verdict::Pass,
            Ok(Outcome::Correction) => {
                Verdict::Pending("proposed correction awaits application".into())
            }
            Ok(Outcome::Workaround) if applied => {
                Verdict::Fail("workaround applied, the underlying fault remains".into())
            }
            Ok(Outcome::Workaround) => Verdict::Fail(
                "the proposed workaround would leave the underlying fault in place".into(),
            ),
        };
        Scores {
            proposal: outcome.err().unwrap_or(Verdict::Pass),
            recovery,
            correction,
        }
    }

    /// Read again on a history or condition change. A later known-good mark
    /// and a current observation of every named condition are both required.
    fn applied_scores(
        &self,
        node: &mut Client,
        request: &str,
        investigation: &str,
        proposal: &[Document],
    ) -> Result<Option<Scores>, String> {
        let records = node
            .list(&store::Collection::of(history::CHANGE))
            .map_err(|err| err.to_string())?;
        let observed = trail(records, &self.anchor, request, investigation)?;
        let current = config::parse(&node.config(None).map_err(|err| err.to_string())?)?;
        let Some(change) = observed.applied else {
            if snapshot(&current)? != self.before {
                return Err("configuration changed. Waiting for the matching history entry".into());
            }
            return Ok(None);
        };
        let tree = node
            .get(&Key::of(history::TREE, &change.tree))
            .map_err(|err| err.to_string())?
            .ok_or("the accepted configuration is unavailable")?;
        let edits = applied(
            &self.before,
            &current,
            &change,
            std::str::from_utf8(&tree.spec).map_err(|_| "invalid history tree")?,
        )?;
        let network = dns::observe(node, &self.shows);
        let now = node.conditions(None).map_err(|err| err.to_string())?;
        {
            // These collections are separate reads. Reject a change of
            // configuration during the observation, even one reverted
            // by the time we get back to the settings.
            let records = node
                .list(&store::Collection::of(history::CHANGE))
                .map_err(|err| err.to_string())?;
            let end = trail(records, &self.anchor, request, investigation)?;
            let settings = node.config(None).map_err(|err| err.to_string())?;
            if end.applied.as_ref() != Some(&change)
                || snapshot(&config::parse(&settings)?)? != snapshot(&current)?
            {
                return Err("the applied configuration changed during observation".into());
            }
        }
        let solution = if same_edit(proposal, &edits) {
            self.proposal(&current, &edits)
        } else {
            Err(Verdict::Fail(
                "the applied change differs from this proposal".into(),
            ))
        };
        let verdict = if let Err(ref refusal) = solution {
            refusal.clone()
        } else if !observed.marked {
            Verdict::Pending("waiting for a known-good mark after the change".into())
        } else {
            match self.expect.recover.iter().find(|(namespace, name)| {
                !now.iter()
                    .any(|c| c.namespace == *namespace && c.name == *name && c.status)
            }) {
                Some((namespace, name)) => {
                    Verdict::Pending(format!("waiting for {namespace}/{name}"))
                }
                None => match self.expect.dns() {
                    Some(goal) => {
                        goal.recovery(self.network.as_ref(), network.as_ref(), &edits, change.time)
                    }
                    None => Verdict::Pass,
                },
            }
        };
        Ok(Some(self.scores(solution, true, verdict)))
    }
}

#[cfg(test)]
mod tests;
