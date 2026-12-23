// SPDX-License-Identifier: MPL-2.0

//! One review for the terminal, desktop and drill player.
//!
//! A change number tells us where to look. Only the documents, the live
//! configuration they replace and the connection that supplied both can
//! tell us what the person approved. Keep them together across the prompt.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::DerefMut,
};

use config::Document;
use platform::pki::Credentials;
use protocol::client::review::{Approved, Review};
use store::{
    Key,
    client::{Client, Decision, Edit},
};

use super::{CHANGE, Change, Endpoint, History, REACH, fields, name, read_connected, table, yaml};

/// The historical snapshots say which namespaces we intend to replace.
/// Only a live configuration read can supply the parent of the edit.
#[derive(Debug)]
pub(super) struct Snapshots {
    target: Change,
    newest: u64,
    now: BTreeMap<String, String>,
    then: BTreeMap<String, String>,
}

pub(super) fn revert(history: &History, number: Option<u64>) -> Result<Snapshots, String> {
    let newest = *history
        .changes
        .keys()
        .next_back()
        .ok_or("the node has no history yet")?;
    let target = history.target(number)?;
    history.read_for(&[newest, target], false)?;
    for change in [target, newest] {
        if !history.whole(change) {
            return Err(format!(
                "change #{change}'s config isn't all on the node any more, so it can't be put back"
            ));
        }
    }
    Ok(Snapshots {
        target: history.changes[&target].clone(),
        newest,
        now: history.documents(newest)?,
        then: history.documents(target)?,
    })
}

/// Each ID must denote exactly one operation. Collect in address order
/// so the order of documents in a read does not affect the comparison.
fn indexed(text: &str) -> Result<BTreeMap<String, Document>, String> {
    let mut documents = BTreeMap::new();
    for document in config::parse(text)? {
        let id = document.id();
        if documents.insert(id.clone(), document).is_some() {
            return Err(format!("the config lists {id} more than once"));
        }
    }
    Ok(documents)
}

impl Snapshots {
    /// Check the namespaces the history describes before computing any
    /// deletions. A new document can arrive before its history entry does.
    fn replacement(&self, base: &str) -> Result<String, String> {
        let current = indexed(base)?;
        let namespaces: BTreeSet<_> = self.now.keys().chain(self.then.keys()).collect();
        let mut documents = Vec::new();
        for namespace in namespaces {
            let old = self.now.get(namespace);
            let new = self.then.get(namespace);
            let live: Vec<_> = current
                .values()
                .filter(|document| &document.namespace == namespace)
                .collect();
            let recorded = indexed(old.map_or("", String::as_str))?;
            if !live.iter().copied().eq(recorded.values()) {
                return Err(format!(
                    "the {namespace} config differs from change #{}. Read the history again before reverting",
                    self.newest
                ));
            }
            if old == new {
                continue;
            }
            // Restore a changed namespace in full. Include a deletion for
            // every document absent from the target, even if none remain.
            let desired = indexed(new.map_or("", String::as_str))?;
            documents.extend(desired.values().map(ToString::to_string));
            for document in live {
                let id = document.id();
                if !desired.contains_key(&id) {
                    documents.push(Document::deletion(&id)?.to_string());
                }
            }
        }
        Ok(documents.join("---\n"))
    }
}

/// Generate every line from the actual edit. A separate diff between
/// two historical entries could miss a deletion in the submitted text.
fn lines(base: &str, documents: &str) -> Result<Vec<[String; 2]>, String> {
    let before = indexed(base)?;
    let mut rows = Vec::new();
    let mut counts = BTreeMap::new();
    for (address, document) in indexed(documents)? {
        let what = match (before.get(&address), document.delete) {
            (None, true) => return Err(format!("there is no {address} to remove")),
            (Some(_), true) => "removed".to_owned(),
            (None, false) => {
                let added = fields(&[], &yaml(&document.spec_text()));
                if added.is_empty() {
                    "added".to_owned()
                } else {
                    format!("added ({added})")
                }
            }
            (Some(old), false) if old == &document => continue,
            (Some(old), false) => {
                let changes = fields(&yaml(&old.spec_text()), &yaml(&document.spec_text()));
                if changes.is_empty() {
                    format!(
                        "{} → {}",
                        old.spec_text().trim_end(),
                        document.spec_text().trim_end()
                    )
                } else {
                    changes
                }
            }
        };
        *counts.entry(name(&address)).or_insert(0usize) += 1;
        rows.push([address, what]);
    }
    // Different namespaces or facets can publish the same kind and
    // name. Only shorten an address when it identifies a unique row.
    for [address, _] in &mut rows {
        let label = name(address);
        if counts[&label] == 1 {
            *address = label;
        }
    }
    Ok(rows)
}

/// An interactive review owns its client. Automatic drill cleanup borrows
/// the client that planted the change, including its signing identity.
struct Target<C> {
    endpoint: Endpoint,
    node: C,
    change: Change,
}

type Plan<C> = Review<Target<C>, String, String, Vec<[String; 2]>>;
type DecisionToRevert<C> = Approved<Target<C>, String, String>;

fn review<C: DerefMut<Target = Client>>(
    endpoint: &Endpoint,
    mut node: C,
    snapshots: Snapshots,
    automatic: Option<&Restoration>,
) -> Result<Plan<C>, String> {
    // This is the only read of the parent. Its exact bytes survive the
    // prompt, including the order and formatting of unchanged documents.
    let base = node.config(None).map_err(|err| err.to_string())?;
    let documents = snapshots.replacement(&base)?;
    if let Some(restore) = automatic {
        restore.check(&snapshots.target, &base, &documents)?;
    }
    Review::new(
        Target {
            endpoint: endpoint.clone(),
            node,
            change: snapshots.target,
        },
        base,
        documents,
        |_, base, documents| lines(base, documents),
    )
}

/// The apply consumes both the approval and its original connection.
/// An uncertain reply cannot be retried with this decision.
fn submit<C: DerefMut<Target = Client>>(
    decision: DecisionToRevert<C>,
    signer: Option<&Credentials>,
) -> Result<(C, Option<String>), String> {
    decision.submit(
        |Target {
             mut node, change, ..
         },
         base,
         documents| {
            // A history number can be reused after a reinstall. Check that
            // the same entry still names the reviewed tree. Never rebuild it.
            let key = Key::of(CHANGE, &change.number.to_string());
            let current = node.get(&key).map_err(|err| err.to_string())?;
            if !current.is_some_and(|record| {
                Change::parse(change.number, &String::from_utf8_lossy(&record.spec)) == change
            }) {
                return Err(format!(
                    "change #{} no longer matches the review. Nothing was sent",
                    change.number
                ));
            }
            if let Some(signer) = signer {
                node.sign_as(signer).map_err(|err| err.to_string())?;
            }
            let edit = Edit {
                namespace: None,
                base: &base,
            };
            let outcome = node
                .submit_documents(&documents, Some(edit), None)
                .map_err(|err| err.to_string())?;
            let refusal = match outcome {
                Decision::Accepted(_) => None,
                Decision::AwaitingPublication(_) => return Err(store::client::PENDING.into()),
                Decision::Refused(verdicts) => Some(
                    verdicts
                        .into_iter()
                        .filter_map(|verdict| verdict.rejection)
                        .collect::<Vec<_>>()
                        .join("\n  "),
                ),
            };
            Ok((node, refusal))
        },
    )
}

/// An unchanged configuration needs no approval and cannot be submitted.
pub enum Reverting {
    Already(u64),
    To(Revert),
}

/// The proposed return to an earlier configuration. A prompt can borrow
/// this value to display it, then consume it once or drop it to cancel.
pub struct Revert(Box<Plan<Box<Client>>>);

/// An approved edit. Submission accepts no substitute documents or node.
#[must_use]
pub struct ApprovedRevert(DecisionToRevert<Box<Client>>);

/// Start a review on one connection. A missing number selects the newest
/// known-good mark at preparation time.
pub fn prepare_revert(endpoint: &Endpoint, number: Option<u64>) -> Result<Reverting, String> {
    let mut node = endpoint
        .connect_once(Some(REACH))
        .map_err(|err| err.to_string())?;
    let history = read_connected(&mut node, &|history| history.reverting(number), false)?;
    prepare_read(endpoint, node, &history, number)
}

/// Drill stop also checks its note against this history before review.
pub(crate) fn prepare_read(
    endpoint: &Endpoint,
    node: Client,
    history: &History,
    number: Option<u64>,
) -> Result<Reverting, String> {
    let plan = review(endpoint, Box::new(node), revert(history, number)?, None)?;
    if plan.preview().is_empty() {
        return Ok(Reverting::Already(plan.target().change.number));
    }
    Ok(Reverting::To(Revert(Box::new(plan))))
}

/// Automatic cleanup has a narrower mandate than a person choosing a
/// historical configuration. It may undo only the drill's own edits.
/// Record the original configuration before the first edit, then account
/// for each accepted document in order, including any deletions.
pub(crate) struct Restoration {
    start: Change,
    original: BTreeMap<String, Document>,
    expected: BTreeMap<String, Document>,
}

fn project(state: &mut BTreeMap<String, Document>, edits: impl IntoIterator<Item = Document>) {
    for document in edits {
        if document.delete {
            state.remove(&document.id());
        } else {
            state.insert(document.id(), document);
        }
    }
}

impl Restoration {
    pub(crate) fn capture(history: &History, start: Change, base: &str) -> Result<Self, String> {
        let original = indexed(base)?;
        if !history.whole(start.number) {
            return Err(format!(
                "change #{} has incomplete configuration history. Nothing was applied",
                start.number
            ));
        }
        let recorded = history
            .documents(start.number)?
            .into_values()
            .collect::<Vec<_>>()
            .join("---\n");
        if indexed(&recorded)? != original {
            return Err(format!(
                "cannot verify change #{} against the live configuration. Nothing was applied",
                start.number
            ));
        }
        Ok(Self {
            start,
            expected: original.clone(),
            original,
        })
    }

    pub(crate) fn accepted(&mut self, documents: &[Document]) {
        project(&mut self.expected, documents.iter().cloned());
    }

    pub(crate) fn matches(&self, base: &str) -> Result<bool, String> {
        Ok(indexed(base)? == self.expected)
    }

    /// The same post-setup configuration that guards a drill's automatic undo.
    pub(crate) fn expected(&self) -> impl Iterator<Item = &Document> {
        self.expected.values()
    }

    pub(crate) fn after(&self) -> u64 {
        self.start.number
    }

    fn check(&self, target: &Change, base: &str, documents: &str) -> Result<(), String> {
        let mut current = indexed(base)?;
        if target == &self.start && current == self.expected {
            // Even the starting history entry can lag behind the live
            // configuration. Undoing the drill must restore that exact state.
            project(&mut current, config::parse(documents)?);
            if current == self.original {
                return Ok(());
            }
        }
        Err(format!(
            "the config changed outside this drill. Review change #{} before putting it back",
            self.after()
        ))
    }

    pub(crate) fn restore(
        &self,
        endpoint: &Endpoint,
        node: &mut Client,
        history: &History,
    ) -> Result<Option<String>, String> {
        let snapshots = revert(history, Some(self.after()))?;
        let plan = review(endpoint, node, snapshots, Some(self))?;
        if plan.preview().is_empty() {
            return Ok(None);
        }
        submit(plan.approve(), None).map(|(_, refusal)| refusal)
    }
}

impl Revert {
    pub fn endpoint(&self) -> &Endpoint {
        &self.0.target().endpoint
    }

    pub fn target(&self) -> u64 {
        self.0.target().change.number
    }

    pub fn lines(&self) -> &[[String; 2]] {
        self.0.preview()
    }

    pub fn preview(&self) -> String {
        format!(
            "back to the config after #{}:\n{}",
            self.target(),
            table(self.lines())
        )
    }

    pub fn approve(self) -> ApprovedRevert {
        ApprovedRevert(self.0.approve())
    }
}

impl ApprovedRevert {
    /// Return the owners' reasons for refusal or None on acceptance.
    pub fn apply(self, signer: Option<&Credentials>) -> Result<Option<String>, String> {
        self.apply_and_return(signer).map(|(_, refusal)| refusal)
    }

    /// A drill watches the original node until every condition holds.
    pub(crate) fn apply_and_return(
        self,
        signer: Option<&Credentials>,
    ) -> Result<(Box<Client>, Option<String>), String> {
        submit(self.0, signer)
    }
}

/// What `config revert` says when the config is as it was after change
/// `target` already. `drill stop` says it too.
pub fn already(target: u64) -> String {
    format!("the config is as it was after #{target} already\n")
}

/// What `config revert` says once the node took it. `drill stop` too.
pub const APPLIED: &str = "applied: the node records it as a new change\n";

/// How `config revert` words the owners' refusal `why`, a line each, for
/// a signer or none (`signed`).
pub fn refused(why: &str, signed: bool) -> String {
    format!(
        "the node refused it, and nothing changed:\n  {why}{}{}",
        crate::signer::unsigned(signed, why),
        if why.contains(" requires ") {
            concat!(
                "\n",
                env!("CLI"),
                " console's e and f walk through fixing a broken rule"
            )
        } else {
            ""
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_kind_name_does_not_hide_which_namespace_changes() {
        let before = "api:\n  namespace: garden\n  kind: Light\n  version: v1\nspec:\n  level: 1\n";
        let add = before.replace("garden", "nursery");
        let remove = Document::deletion("garden.Light.v1").unwrap();
        let rows = lines(before, &format!("{remove}---\n{add}")).unwrap();
        assert_eq!(rows[0], ["garden.Light.v1", "removed"]);
        assert_eq!(rows[1][0], "nursery.Light.v1");
        assert!(rows[1][1].contains("level: — → 1"));
    }
}
