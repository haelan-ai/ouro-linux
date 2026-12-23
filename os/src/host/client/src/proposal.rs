// SPDX-License-Identifier: MPL-2.0

//! A program finds something worth changing in the config and proposes it.
//! A person reads what that would change now, then signs exactly that.
//!
//! The proposal is a record of the program's own, of any type whose
//! schema says `history: proposal`. [config::edit] says which of its
//! fields name the change. [review()] keeps the record, the config it was
//! read against and the connection that supplied both together until the
//! person decides. The apply names the record, so the history leads from
//! the change back to what proposed it. The node refuses it if the config
//! changed since, or once the proposal says it was declined.

use config::edit::{Changed, Edit, changed};
use platform::pki::Credentials;
use protocol::client::review;
use store::{Read, Record, client::Client};

/// Why a proposal the config already holds isn't sent.
pub const NOTHING: &str = "nothing to approve: the config already has this fix";

/// Where the decision goes, and the proposal it is about, as it was read.
struct Target {
    node: Client,
    record: Record,
}

impl Target {
    /// A decision names the proposal we read on this connection. Reading
    /// it again can detect a replacement during the conversation. The
    /// owner still judges the request at intake.
    fn unchanged(mut self) -> Result<Self, String> {
        let current = self
            .node
            .get(&self.record.key)
            .map_err(|err| err.to_string())?;
        if current.is_none_or(|record| record.version != self.record.version) {
            return Err("the proposal changed. Review it again.".into());
        }
        Ok(self)
    }
}

/// What the person reads, made from what they would sign.
struct Preview {
    action: String,
    changed: Changed,
    document: String,
    parent: String,
}

/// A review bound to one node, proposal and config parent. Dropping it
/// leaves the proposal open.
pub struct Review(review::Review<Target, String, Edit, Preview>);

/// Read the proposal at `address` and the config it would change once,
/// before asking anyone to sign.
pub fn review(mut node: Client, address: &str) -> Result<Review, String> {
    let key = store::links::key(address).ok_or_else(|| {
        format!("{address:?} is not <type>/<id>, such as network.Link.v1.configuration/eth0")
    })?;
    let record = node
        .get(&key)
        .map_err(|err| err.to_string())?
        .ok_or_else(|| format!("the store holds nothing at {address}"))?;
    Review::of(node, record)
}

fn digest(text: &str) -> String {
    platform::release::hex(&platform::attest::sha256(text.as_bytes()))
}

impl Review {
    /// The same for a `record` already read over `node`.
    pub fn of(mut node: Client, record: Record) -> Result<Self, String> {
        let edit = Edit::read(&record.spec)?;
        let base = node
            .config(Some(&edit.document().namespace))
            .map_err(|err| err.to_string())?;
        let target = Target { node, record };
        review::Review::new(target, base, edit, |_, base, edit| {
            let change = edit.document();
            let document = change.to_string();
            let changed = changed(base, &document)?;
            // Removal requires a matching slot in the namespace.
            if change.delete && !changed.anything {
                return Err(format!("{} isn't in the applied config", change.id()));
            }
            Ok(Preview {
                action: edit.action(),
                changed,
                document,
                parent: base.clone(),
            })
        })
        .map(Self)
    }

    /// The proposal as it was read.
    pub fn record(&self) -> &Record {
        &self.0.target().record
    }

    /// The change in words, made from the document that would be signed.
    pub fn action(&self) -> &str {
        &self.0.preview().action
    }

    pub fn changes(&self) -> &[String] {
        &self.0.preview().changed.lines
    }

    /// Whether approving would change the config at all: false when it
    /// already holds the proposal.
    pub fn changes_anything(&self) -> bool {
        self.0.preview().changed.anything
    }

    /// Whether a person said no to the proposal: the node refuses
    /// approving it.
    pub fn declined(&self) -> bool {
        Read::of(&self.record().spec).get("declined") == Some("yes")
    }

    pub fn document(&self) -> &str {
        &self.0.preview().document
    }

    pub fn parent(&self) -> &str {
        &self.0.preview().parent
    }

    /// The caller matches something kept apart, such as a drill's grade,
    /// to this exact change. The digest carries no authority to accept or
    /// decline a proposal.
    pub fn edit_digest(&self) -> String {
        digest(self.document())
    }

    pub fn parent_digest(&self) -> String {
        digest(self.parent())
    }

    /// Sign exactly what was shown and give the document's ID. The node
    /// rejects a stale parent. A proposal the config already holds isn't
    /// sent: an apply that changes nothing would still be a change in the
    /// history. `confirm` is the proposer's own last check, over the same
    /// connection, once the record is known to be the one shown.
    pub fn approve(
        self,
        signer: Option<&Credentials>,
        confirm: impl FnOnce(&mut Client, &Record) -> Result<(), String>,
    ) -> Result<String, String> {
        if !self.changes_anything() {
            return Err(NOTHING.to_owned());
        }
        self.0.approve().submit(|target, base, edit| {
            let Target { mut node, record } = target.unchanged()?;
            confirm(&mut node, &record)?;
            if let Some(signer) = signer {
                node.sign_as(signer).map_err(|err| err.to_string())?;
            }
            node.set_timeout(None);
            // Based on the config as read, so a change made since is
            // refused, and linked to the proposal, so the history names
            // the one it came from.
            let change = edit.document();
            let (active, verdicts) = node
                .apply_with_parent_from(
                    &change.to_string(),
                    Some(&change.namespace),
                    &base,
                    &record.key.to_string(),
                )
                .map_err(|err| err.to_string())?;
            if active {
                return Ok(change.id());
            }
            let why = verdicts
                .into_iter()
                .filter_map(|verdict| verdict.rejection)
                .collect::<Vec<_>>()
                .join("\n  ");
            Err(format!(
                "the node refused it, and nothing changed:\n  {why}{}",
                crate::signer::unsigned(signer.is_some(), &why)
            ))
        })
    }

    /// The original connection, for another decision about the proposal
    /// that was shown, such as declining it. The review is spent.
    pub fn into_client(self) -> Result<Client, String> {
        self.0
            .approve()
            .submit(|target, _, _| target.unchanged().map(|target| target.node))
    }
}

#[cfg(test)]
mod tests {
    use config::{
        owner::Owner,
        schema::{Field, Kind, Namespace, Shape},
    };
    use store::{Collection, Key, client::Client};

    use super::*;

    const EXAMPLE: Namespace = Namespace::new("example", "a test's namespace");
    static THING: Shape = Shape::Map(&[Field {
        name: "servers",
        shape: Shape::List(&Shape::Text),
        required: false,
        description: "a test's servers",
    }]);
    const KIND: &str = "example.Thing.v1.configuration";
    /// A program of its own keeps what it proposes here.
    const REPORT: &str = "lab.Report.v1.state";

    struct Bench {
        node: harness::node::Node,
        proposer: Client,
    }

    impl Bench {
        fn start(name: &str) -> Self {
            let owner = Owner::new(
                &EXAMPLE,
                &[const { Kind::new(KIND, "a test's kind", &THING) }],
            );
            let node =
                harness::node::start(name, owner, |_| Ok(()), &harness::world::World::default());
            let mut proposer = Client::connect(&node.socket).unwrap();
            proposer
                .claim_persisted_described(
                    &[Collection::of(REPORT)],
                    true,
                    "description: a report\nhistory: proposal\n",
                )
                .unwrap();
            Self { node, proposer }
        }

        fn propose(&mut self, id: &str, fields: &str) -> Record {
            self.proposer
                .create(Key::of(REPORT, id), store::door::text(fields.to_owned()))
                .unwrap()
        }

        fn review(&self, id: &str) -> Result<Review, String> {
            let node = Client::connect(&self.node.socket).unwrap();
            review(node, &format!("{REPORT}/{id}"))
        }

        fn set(&mut self, server: &str) -> String {
            let text = format!(
                "api:\n  namespace: example\n  kind: Thing\n  version: v1\n  facet: configuration\nspec:\n  servers:\n    - {server}\n"
            );
            assert!(self.node.client.apply(&text).unwrap().0);
            self.config()
        }

        fn config(&mut self) -> String {
            self.node.client.config(Some("example")).unwrap()
        }

        /// The record each apply so far was based on, if any.
        fn based_on(&mut self) -> Vec<Option<String>> {
            self.node
                .client
                .list(&Collection::of(config::APPLIED))
                .unwrap()
                .iter()
                .map(|applied| Read::of(&applied.spec).get("based-on").map(str::to_owned))
                .collect()
        }
    }

    const SET: &str =
        "reason: Because.\ntype: example.Thing.v1.configuration\nspec: |\n  servers:\n    - b\n";

    fn taken(_: &mut Client, _: &Record) -> Result<(), String> {
        Ok(())
    }

    fn refusal<T>(result: Result<T, String>) -> String {
        result.err().expect("a refusal")
    }

    #[test]
    fn approving_a_review_after_another_edit_preserves_the_newer_config() {
        let mut bench = Bench::start("proposal-stale");
        let before = bench.set("a");
        bench.propose("one", SET);
        let review = bench.review("one").unwrap();
        assert_eq!(
            review.action(),
            r#"Set example.Thing.v1.configuration with servers = ["b"]."#
        );
        assert_eq!(
            review.changes(),
            [r#"example.Thing.v1.configuration   servers  ["a"] → ["b"]"#]
        );
        assert!(review.changes_anything());
        assert_eq!(review.parent(), before);
        assert_eq!(review.parent_digest(), store::parent(&before));
        assert_eq!(review.edit_digest(), store::parent(review.document()));

        let latest = bench.set("c");
        let why = refusal(review.approve(None, taken));
        assert!(why.contains("made against an older config"), "{why}");
        assert_eq!(bench.config(), latest);
        // Read again, it is approved, and the history leads back to it.
        let fresh = bench.review("one").unwrap();
        assert_eq!(fresh.parent(), latest);
        assert_eq!(fresh.approve(None, taken).unwrap(), KIND);
        assert_eq!(
            bench.based_on().last().unwrap().as_deref(),
            Some("lab.Report.v1.state/one")
        );
        // Once the config holds it, nothing is sent, so nothing is applied.
        let applied = bench.config();
        let held = bench.review("one").unwrap();
        assert!(!held.changes_anything());
        assert_eq!(refusal(held.approve(None, taken)), NOTHING);
        assert_eq!(bench.config(), applied);
        assert_eq!(bench.based_on().len(), 3);
    }

    #[test]
    fn a_removal_takes_out_only_what_the_config_holds() {
        let mut bench = Bench::start("proposal-removal");
        bench.propose("one", "remove: example.Thing.v1.configuration\n");
        assert_eq!(
            refusal(bench.review("one")),
            "example.Thing.v1.configuration isn't in the applied config"
        );
        bench.set("a");
        let review = bench.review("one").unwrap();
        assert_eq!(review.action(), "Remove example.Thing.v1.configuration.");
        assert_eq!(
            review.changes(),
            ["example.Thing.v1.configuration   taken out"]
        );
        assert_eq!(review.approve(None, taken).unwrap(), KIND);
        assert_eq!(bench.config(), "");
    }

    /// Nothing is signed or sent for a proposal other than the one shown,
    /// whichever the decision, nor once its proposer no longer stands
    /// behind it.
    #[test]
    fn a_decision_is_about_the_proposal_that_was_shown() {
        const CHANGED: &str = "the proposal changed. Review it again.";
        let mut bench = Bench::start("proposal-changed");
        let before = bench.set("a");
        let first = bench.propose("one", SET);
        let review = bench.review("one").unwrap();
        assert_eq!(review.record(), &first);
        let withdrawn = review.approve(None, |node, record| {
            assert_eq!(node.get(&record.key).unwrap().as_ref(), Some(&first));
            Err("no longer so".to_owned())
        });
        assert_eq!(refusal(withdrawn), "no longer so");
        assert!(bench.review("one").unwrap().into_client().is_ok());

        let approving = bench.review("one").unwrap();
        let declining = bench.review("one").unwrap();
        let gone = bench.review("one").unwrap();
        let declined = bench
            .proposer
            .update(
                &first.key,
                first.version,
                store::door::text(format!("{SET}declined: yes\n")),
            )
            .unwrap();
        let unasked = |_: &mut Client, _: &Record| -> Result<(), String> {
            unreachable!("another proposal than the one shown")
        };
        assert_eq!(refusal(approving.approve(None, unasked)), CHANGED);
        assert_eq!(refusal(declining.into_client()), CHANGED);
        // The node itself refuses one its proposer marked declined.
        let said = bench.review("one").unwrap();
        assert!(said.declined());
        let why = refusal(said.approve(None, taken));
        assert_eq!(
            why,
            "the node refused it, and nothing changed:\n  based-on names a declined proposal: lab.Report.v1.state/one"
        );
        bench.proposer.delete(&first.key, declined.version).unwrap();
        assert_eq!(refusal(gone.into_client()), CHANGED);
        assert_eq!(
            refusal(bench.review("one")),
            "the store holds nothing at lab.Report.v1.state/one"
        );
        assert!(refusal(bench.review("")).contains("is not <type>/<id>"));
        assert_eq!(bench.config(), before);
    }
}
