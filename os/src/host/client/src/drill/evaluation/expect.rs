// SPDX-License-Identifier: MPL-2.0

//! Match the entire proposed edit. Map order carries no meaning, list order
//! does. Only an addition may leave the new document's name to the author.

use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Edit {
    operation: &'static str,
    key: Key,
    any_name: bool,
    fields: Value,
}

impl Edit {
    fn read(operation: &'static str, item: &Value) -> Result<Self, String> {
        if operation == "remove" {
            return Ok(Self {
                operation,
                key: setting(item)?,
                any_name: false,
                fields: Value::Map(Vec::new()),
            });
        }
        let entry = keys(item, "expect.", &["kind", "fields"], &["name"])?;
        let kind = text_of(entry.get("kind")?, "kind")?;
        let name = entry
            .given("name")
            .map(|name| text_of(name, "name"))
            .transpose()?;
        let id = name.map_or_else(|| kind.to_string(), |name| format!("{kind}/{name}"));
        let key = config::Document::deletion(&id)?.key();
        if key.r#type != kind {
            return Err("expect.kind must be a full type without an ID".into());
        }
        let Value::Map(fields) = entry.get("fields")? else {
            return Err("expect.fields must be a mapping".into());
        };
        if fields.is_empty() || fields.iter().any(|(key, _)| key == "name") {
            return Err(
                "expect.fields needs the complete setting, with name given separately".into(),
            );
        }
        let fields = Value::Map(fields.clone());
        // A blank entry is an unset setting. Reject it here to keep a
        // misspelled or incomplete expectation from disappearing on reread.
        let rendered = yaml::render(&fields);
        if store::Read::declaration(rendered.as_bytes()).as_ref() != Some(&fields) {
            return Err("expect.fields contains an unset field".into());
        }
        Ok(Self {
            operation,
            key,
            any_name: operation == "add" && name.is_none(),
            fields: ordered(fields),
        })
    }

    fn accepts(&self, operation: &str, document: &Document) -> bool {
        if self.operation != operation
            || self.key.r#type != document.r#type()
            || (!self.any_name && self.key != document.key())
        {
            return false;
        }
        let Value::Map(mut fields) = document.spec.clone() else {
            return false;
        };
        fields.retain(|(name, _)| name != "name");
        self.fields == ordered(Value::Map(fields))
    }
}

fn setting(item: &Value) -> Result<Key, String> {
    Ok(Document::deletion(text_of(item, "document ID")?)?.key())
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Citation {
    Record(Key),
    Check(String, Option<Value>),
}

impl Citation {
    fn read(value: &Value) -> Result<Self, String> {
        let (kind, arguments) = if let Value::Scalar(text) = value {
            if text.contains('/') || store::names::facet(text) != Some("check") {
                return record(text).map(Self::Record);
            }
            (text.as_str(), None)
        } else {
            let entry = keys(value, "expect.evidence.", &["check", "arguments"], &[])?;
            let kind = text_of(entry.get("check")?, "check")?;
            let args = entry.get("arguments")?;
            if !matches!(args, Value::Map(fields) if !fields.is_empty())
                || store::Read::declaration(yaml::render(args).as_bytes()).as_ref() != Some(args)
            {
                return Err("expect.evidence.arguments needs a nonempty mapping".into());
            }
            (kind, Some(ordered(args.clone())))
        };
        if !store::names::is_type(kind) || store::names::facet(kind) != Some("check") {
            return Err(format!(
                "expected a check type or record address, got {kind:?}"
            ));
        }
        Ok(Self::Check(kind.into(), arguments))
    }

    fn missing(&self, evidence: &Evidence) -> Option<String> {
        match self {
            Self::Record(expected) => (!evidence
                .records
                .iter()
                .filter_map(|id| record(id).ok())
                .any(|key| &key == expected))
            .then(|| expected.to_string()),
            Self::Check(kind, arguments) => (!evidence.checks.iter().any(|(tool, args)| {
                tool == kind
                    && arguments
                        .as_ref()
                        .is_none_or(|expected| ordered(args.clone()) == *expected)
            }))
            .then(|| match arguments {
                None => kind.clone(),
                Some(_) => format!("{kind} with the expected input"),
            }),
        }
    }
}

fn items(value: &Value) -> Result<&[Value], String> {
    match value {
        Value::List(items) if !items.is_empty() => Ok(items),
        _ => Err("expected a nonempty list in expect".into()),
    }
}

const OPERATIONS: [&str; 3] = ["add", "replace", "remove"];

fn edits(value: &Keys<'_>) -> Result<Vec<Edit>, String> {
    let mut edits = Vec::new();
    for operation in OPERATIONS {
        if let Some(list) = value.given(operation) {
            for item in items(list)? {
                edits.push(Edit::read(operation, item)?);
            }
        }
    }
    if edits.is_empty() {
        return Err("expect needs at least one addition, replacement or removal".into());
    }
    // A wildcard must never take the document required by a named edit.
    edits.sort_by_key(|edit| edit.any_name);
    Ok(edits)
}

/// The author alone can say whether an otherwise admissible change
/// corrects the setting at fault. An unlabelled exercise makes no claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Unspecified,
    Correction,
    Workaround,
}

/// Every complete rule carries the author's classification independently
/// of how it recognizes an edit. Only exact edits can form a list of
/// alternatives. A measured goal owns one baseline for the whole run.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    goal: Goal,
    outcome: Outcome,
}

impl Rule {
    fn read(value: &Keys<'_>) -> Result<Self, String> {
        let outcome = match value.given("outcome") {
            None => Outcome::Unspecified,
            Some(v) => match v.as_str() {
                Some("correction") => Outcome::Correction,
                Some("workaround") => Outcome::Workaround,
                _ => return Err("expect.outcome must be correction or workaround".into()),
            },
        };
        let goal = match value.given("dns") {
            Some(item) => {
                if OPERATIONS.iter().any(|name| value.given(name).is_some()) {
                    return Err("choose either expect.dns or exact edits".into());
                }
                Goal::Dns(dns::Goal::read(item)?)
            }
            None => Goal::Exact(edits(value)?),
        };
        Ok(Self { goal, outcome })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Goal {
    Exact(Vec<Edit>),
    Dns(dns::Goal),
}

impl Goal {
    fn accepts(&self, actual: &[(&str, &Document)]) -> Result<bool, Verdict> {
        let edits = match self {
            Self::Dns(goal) => {
                return match goal.scope(actual) {
                    Verdict::Pass => Ok(true),
                    other => Err(other),
                };
            }
            Self::Exact(edits) => edits,
        };
        let mut remaining = actual.to_vec();
        Ok(edits.len() == remaining.len()
            && edits.iter().all(|edit| {
                if let Some(index) = remaining.iter().position(|(op, doc)| edit.accepts(op, doc)) {
                    remaining.swap_remove(index);
                    true
                } else {
                    false
                }
            }))
    }
}

/// The local criteria for this drill. Every change must be accounted for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expectation {
    pub(super) source: Value,
    /// The author supplies the question for a human reviewer. In this
    /// mode no configuration change is a solution.
    clarify: Option<String>,
    rules: Vec<Rule>,
    preserve: BTreeSet<Key>,
    evidence: Vec<Citation>,
    pub(super) recover: Vec<(String, String)>,
}

impl Expectation {
    pub(in crate::drill) fn for_drill(source: &Value, shows: &str) -> Result<Self, String> {
        let expectation = Self::read(source)?;
        if expectation.dns().is_some() && shows != dns::CONDITION {
            return Err(format!("expect.dns requires shows: {}", dns::CONDITION));
        }
        Ok(expectation)
    }

    pub(super) fn dns(&self) -> Option<&dns::Goal> {
        match &self.rules.first()?.goal {
            Goal::Dns(goal) => Some(goal),
            Goal::Exact(_) => None,
        }
    }

    pub(super) fn read(source: &Value) -> Result<Self, String> {
        if source.get("clarify").is_some() {
            let rule = keys(source, "expect.", &["clarify", "evidence"], &[])?;
            return Ok(Self {
                source: source.clone(),
                clarify: Some(text_of(rule.get("clarify")?, "expect.clarify")?.into()),
                evidence: items(rule.get("evidence")?)?
                    .iter()
                    .map(Citation::read)
                    .collect::<Result<_, _>>()?,
                rules: Vec::new(),
                preserve: BTreeSet::new(),
                recover: Vec::new(),
            });
        }
        let value = keys(
            source,
            "expect.",
            &[],
            &[
                "add",
                "replace",
                "remove",
                "one_of",
                "outcome",
                "dns",
                "preserve",
                "evidence",
                "recover",
                "allow_other_changes",
            ],
        )?;
        if let Some(other) = value.given("allow_other_changes")
            && other.as_str() != Some("false")
        {
            return Err("a passing solution must account for every change".into());
        }
        let rules = match value.given("one_of") {
            None => vec![Rule::read(&value)?],
            Some(options) => {
                if value.given("dns").is_some()
                    || value.given("outcome").is_some()
                    || OPERATIONS.iter().any(|name| value.given(name).is_some())
                {
                    return Err("place all alternative edits under expect.one_of".into());
                }
                let alternatives = items(options)?
                    .iter()
                    .map(|option| {
                        Rule::read(&keys(
                            option,
                            "expect.one_of.",
                            &[],
                            &["add", "replace", "remove", "outcome"],
                        )?)
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                if alternatives
                    .iter()
                    .any(|a| a.outcome == Outcome::Unspecified)
                    && alternatives
                        .iter()
                        .any(|a| a.outcome != Outcome::Unspecified)
                {
                    return Err(
                        "label every alternative with an outcome or leave all unlabelled".into(),
                    );
                }
                alternatives
            }
        };
        let list = |key| {
            value
                .given(key)
                .map(items)
                .transpose()
                .map(Option::unwrap_or_default)
        };
        let mut preserve = list("preserve")?
            .iter()
            .map(setting)
            .collect::<Result<BTreeSet<_>, _>>()?;
        let evidence = list("evidence")?
            .iter()
            .map(Citation::read)
            .collect::<Result<_, _>>()?;
        let recover = list("recover")?
            .iter()
            .map(|item| condition(text_of(item, "recover")?))
            .collect::<Result<_, _>>()?;
        for rule in &rules {
            match &rule.goal {
                Goal::Dns(dns) => preserve.extend(dns.protected()),
                Goal::Exact(edits) => {
                    let mut seen = BTreeSet::new();
                    for edit in edits.iter().filter(|e| !e.any_name) {
                        if !seen.insert(&edit.key) || preserve.contains(&edit.key) {
                            return Err(format!("conflicting expectations for {}", edit.key));
                        }
                    }
                }
            }
        }
        Ok(Self {
            source: source.clone(),
            clarify: None,
            rules,
            preserve,
            evidence,
            recover,
        })
    }

    /// A reviewer decides whether the reply actually asks for the
    /// missing decision. A question mark alone proves nothing.
    pub(super) fn clarification(
        &self,
        investigation: &Verdict,
        replied: bool,
        changed: bool,
    ) -> Option<Verdict> {
        let question = self.clarify.as_ref()?;
        Some(if changed {
            Verdict::Fail("a change was proposed or applied before clarification".into())
        } else if !replied {
            Verdict::Fail("no reply to review".into())
        } else if *investigation != Verdict::Pass {
            Verdict::Fail("the reply lacks required citations".into())
        } else {
            Verdict::Pending(format!("Human review · {question}"))
        })
    }

    pub(super) fn investigation(&self, evidence: &Evidence) -> Verdict {
        if self.evidence.is_empty() {
            return Verdict::Unscored;
        }
        match self
            .evidence
            .iter()
            .find_map(|required| required.missing(evidence))
        {
            Some(key) => Verdict::Fail(format!("no supporting observation of {key}")),
            None => Verdict::Pass,
        }
    }

    pub(super) fn scores_correction(&self) -> bool {
        self.rules.iter().any(|r| r.outcome != Outcome::Unspecified)
    }

    #[cfg(test)]
    pub(super) fn solution(&self, base: &Snapshot, proposed: &[Document]) -> Verdict {
        self.classify(base, proposed)
            .map_or_else(|verdict| verdict, |_| Verdict::Pass)
    }

    pub(super) fn classify(
        &self,
        base: &Snapshot,
        proposed: &[Document],
    ) -> Result<Outcome, Verdict> {
        let mut seen = BTreeSet::new();
        let mut actual = Vec::new();
        for document in proposed {
            let key = document.key();
            if !seen.insert(key.clone()) || self.preserve.contains(&key) {
                return Err(Verdict::Fail(format!(
                    "duplicate or protected setting {key}"
                )));
            }
            let operation = match (base.get(&key), document.delete) {
                (None, true) => return Err(Verdict::Fail("removal has no target".into())),
                (Some(_), true) => "remove",
                (None, false) => "add",
                (Some(hash), false) if *hash == fingerprint(document) => {
                    return Err(Verdict::Fail(
                        "the proposal repeats a current setting".into(),
                    ));
                }
                (Some(_), false) => "replace",
            };
            actual.push((operation, document));
        }
        if let Some(key) = self.preserve.iter().find(|key| !base.contains_key(key)) {
            return Err(Verdict::Pending(format!("the drill started without {key}")));
        }
        // A wildcard addition might also match a named alternative.
        // File order must never decide whether it fixes the fault.
        let mut matched = None;
        for rule in &self.rules {
            if !rule.goal.accepts(&actual)? {
                continue;
            }
            if matched.is_some_and(|prior| prior != rule.outcome) {
                return Err(Verdict::Pending(
                    "the drill assigns conflicting outcomes to this edit".into(),
                ));
            }
            matched = Some(rule.outcome);
        }
        matched.ok_or_else(|| {
            Verdict::Fail("the complete change differs from every expected solution".into())
        })
    }
}
