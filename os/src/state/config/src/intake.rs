// SPDX-License-Identifier: MPL-2.0

//! The intake: runs in `stored`, beside the store, and answers apply and
//! config requests.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use store::{
    Collection, Key, Store, Verdict, Writer,
    request::Reservation,
    server::{Admission, Application, Base, Caller, Intake as Hook},
};

use crate::schema::{Described, Nature, Observed, Shape};
use crate::yaml::Value;
use crate::{APPLIED, Document, NAMESPACE, ONLY, SCHEMA, parse};
use protocol::review::{Invalid, Item, Submission};
use store::configuration::Role;

mod authority;
mod configuration;
mod publication;
mod request;
mod size;
use authority::{Issuer, Origin, Seal};
use publication::{Applied, Due, Stream};
use size::{Delivery, Preview};

/// How long owners have to give their verdicts, and again to commit.
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// How often to clear away committed applies every owner has written.
const SWEEP: Duration = Duration::from_millis(500);

/// How many applies the intake keeps as `APPLIED`, for the history to
/// record before it lets them go.
pub(crate) const KEPT: u64 = 32;

/// A proposal is evidence, never authority. Only a readable, persistent
/// state record can be cited. Refuse a field or a whole collection.
fn proposal(store: &Store, address: &str, granted: Option<&[String]>) -> Result<(), String> {
    let Some(store::links::Address::Record { key, field: None }) = store::links::record(address)
    else {
        return Err(format!(
            "based-on needs one record, <type>[/<id>]: {address}"
        ));
    };
    if granted.is_some_and(|lines| !pki::may(lines, 'r', &key.r#type, pki::Class::State)) {
        return Err(format!("this caller may not read {address}"));
    }
    let schema = Key::new(key.namespace(), &format!("{}.schema", key.r#type), ONLY);
    if !store.persists(&key.collection())
        || store.get(&schema).is_none_or(|schema| {
            let read = store::Read::of(&schema.spec);
            read.get("class") != Some("state") || read.get("history") != Some("proposal")
        })
    {
        return Err(format!("based-on needs a persistent proposal: {address}"));
    }
    store
        .get(&key)
        .map(|_| ())
        .ok_or_else(|| format!("{address} isn't there"))
}

/// Whether the proposal at `address`, which [`proposal`] has admitted,
/// says `declined: yes`: its proposer's mark that a person said no.
fn declined(store: &Store, address: &str) -> bool {
    let Some(store::links::Address::Record { key, field: None }) = store::links::record(address)
    else {
        return false;
    };
    store
        .get(&key)
        .is_some_and(|record| store::Read::of(&record.spec).get("declined") == Some("yes"))
}

/// What starts each of an `APPLIED` record's parts after its header: the
/// signer's certificate, the documents as applied, and the config after.
pub const SECTION: &str = "=== ";

/// How long an envelope's intent waits for its apply to be saved.
const SAVED: Duration = Duration::from_secs(10);

/// How often envelopes waiting for their wave, or soaking, are looked at.
const WAVES: Duration = Duration::from_secs(1);

/// How often to look for verdicts while waiting.
const POLL: Duration = Duration::from_millis(10);

/// The intake for one store.
pub struct Intake {
    /// Embedded stores have no firmware or state partition.
    installed: bool,
    store: Arc<Store>,
    writer: Writer,
    /// Serialize admission and delivery. An earlier unpublished decision
    /// must be visible before the next change can advance the readers.
    applies: Mutex<Stream>,
    /// How long owners have to give their verdicts, and again to commit.
    timeout: Duration,
    /// Whether the node's anchors name a config CA: then it takes only
    /// signed config.
    signing: bool,
    /// The envelopes this node holds, each one's head and the records it
    /// put here, as the `envelope` library's rules keep them.
    envelopes: Mutex<envelope::Node>,
    /// Where each envelope stands here, beyond its head: the phase, why,
    /// and the serial it's about when that isn't the head.
    progress: Mutex<BTreeMap<String, Progress>>,
    /// The signature and authority checked for this exact header.
    seals: Mutex<BTreeMap<envelope::Digest, Seal>>,
    /// Each content's text as it came, by its digest, where it applies.
    texts: Mutex<BTreeMap<envelope::Digest, String>>,
}

/// Where one envelope stands on this node.
#[derive(Clone, Default)]
struct Progress {
    /// waiting, soaking, ready or failed; applied where its content
    /// doesn't apply here.
    phase: String,
    why: Option<String>,
    /// The header it's about, when it isn't the head: a serial waiting
    /// for its wave, or refused.
    target: Option<envelope::Header>,
    /// Since when the node's own readiness has held, while soaking.
    since: Option<Instant>,
}

/// Each envelope's head, as the node publishes it: `serial`, `header`,
/// `content`, `signer`, `phase`, a `record=` line for each record it holds.
pub const ENVELOPE: &str = "config.Envelope.v1.state";

/// Each header the node keeps, by its digest, as a member forwards it: a
/// `header=` line for each of its lines, `signature=` in hex, and a
/// `signer=` line for each line of the signer's certificate.
pub const HEADER: &str = "config.Header.v1.state";

/// Each member's verified result for an envelope, the cluster's.
const RESULT: &str = "cluster.Result.v1.state";

/// Each content the node holds, by its digest, only where it applied: a
/// `content=` line for each line of its documents.
pub const CONTENT: &str = "config.Content.v1.state";

/// An apply that took, described.
const APPLIED_RECORD: Described = Described::new(
    APPLIED,
    "an apply that took, as the intake saw it, for the history to record",
    &[
        Observed {
            name: "requester",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "who applied it",
        },
        Observed {
            name: "time",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "when, in seconds since the Unix epoch",
        },
        Observed {
            name: "intent",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the intent's address, if it was one",
        },
        Observed {
            name: "signer",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "who signed it",
        },
        Observed {
            name: "based-on",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the address of the record whose proposal it applied",
        },
        Observed {
            name: "namespace",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the namespace its parent is the config of",
        },
        Observed {
            name: "parent",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the SHA-256 of the config it was edited from",
        },
        Observed {
            name: "signature",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "its signature, in hex",
        },
        Observed {
            name: "verdict",
            shape: Shape::List(&Shape::Text),
            nature: Nature::Fact,
            description: "each document's verdict",
        },
        Observed {
            name: "certificate",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the signer's certificate, a section",
        },
        Observed {
            name: "envelope",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "an envelope's header, a section",
        },
        Observed {
            name: "applied",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the documents as applied, a section",
        },
        Observed {
            name: "config",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the whole config after it, a section",
        },
    ],
)
.linked(&[("based-on", "record")]);

/// An envelope's head, described.
const HEAD: Described = Described::new(
    "config.Envelope.v1.state",
    "an envelope's head on this node: its serial, the records it holds, and where it stands",
    &[
        Observed {
            name: "serial",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "the head's serial",
        },
        Observed {
            name: "header",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the head's header digest",
        },
        Observed {
            name: "content",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the head's content digest",
        },
        Observed {
            name: "signer",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "who signed the head",
        },
        Observed {
            name: "record",
            shape: Shape::List(&Shape::Text),
            nature: Nature::Fact,
            description: "each record it holds",
        },
        Observed {
            name: "phase",
            shape: Shape::Choice(&["applied", "waiting", "soaking", "ready", "failed"]),
            nature: Nature::Fact,
            description: "where it stands here",
        },
        Observed {
            name: "why",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "why, while it waits or failed",
        },
        Observed {
            name: "target-serial",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "the serial it's about, when that isn't the head",
        },
        Observed {
            name: "target-header",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "that serial's header digest",
        },
        Observed {
            name: "target-content",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "that serial's content digest",
        },
    ],
);

/// A kept header, described.
const KEPT_HEADER: Described = Described::new(
    "config.Header.v1.state",
    "an envelope header this node keeps, signed, for a member to forward",
    &[
        Observed {
            name: "header",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the header, as signed",
        },
        Observed {
            name: "signature",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "its signature, in hex",
        },
        Observed {
            name: "signer",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the signer's certificate",
        },
    ],
);

/// A held content, described.
const HELD_CONTENT: Described = Described::new(
    "config.Content.v1.state",
    "an envelope's content this node holds, where it applied, for a member to forward",
    &[Observed {
        name: "content",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "its documents",
    }],
);

/// The intake for `store`. It claims the proposals and commits, so it is
/// their only writer.
pub fn intake(store: Arc<Store>) -> Result<Arc<dyn Hook>, store::Error> {
    intake_within(store, TIMEOUT)
}

/// Establish the intake's claims before any background work can begin.
fn prepared(store: Arc<Store>, timeout: Duration) -> Result<Intake, store::Error> {
    let writer = store.writer();
    // An apply's passing records, which marks leave out: the history has
    // what they say.
    store.claim_unmarked_described(
        writer,
        &[Collection::new(
            NAMESPACE,
            store.configuration().name(Role::Applied),
        )],
        &APPLIED_RECORD.published(
            &[],
            &[(
                "time",
                crate::schema::Mark::Unit,
                crate::schema::UNIX_SECONDS,
            )],
        ),
    )?;
    for (r#type, described) in [
        (ENVELOPE, &HEAD),
        (HEADER, &KEPT_HEADER),
        (CONTENT, &HELD_CONTENT),
    ] {
        store.claim_described(
            writer,
            &[Collection::new(NAMESPACE, r#type)],
            &described.published(&[], &[]),
        )?;
    }
    let signing = std::fs::read(pki::ANCHORS)
        .ok()
        .and_then(|bytes| pki::Anchors::decode(&bytes))
        .is_some_and(|anchors| anchors.config.is_some());
    Ok(Intake {
        installed: false,
        store,
        writer,
        applies: Mutex::new(Stream::default()),
        timeout,
        signing,
        envelopes: Mutex::new(envelope::Node::new("", &[])),
        progress: Mutex::new(BTreeMap::new()),
        seals: Mutex::new(BTreeMap::new()),
        texts: Mutex::new(BTreeMap::new()),
    })
}

/// The intake for `store`, giving owners `timeout` to answer, where tests
/// need it shorter than [`TIMEOUT`].
pub fn intake_within(store: Arc<Store>, timeout: Duration) -> Result<Arc<dyn Hook>, store::Error> {
    Ok(start(prepared(store, timeout)?))
}

/// On the node, recovery enters through the dedicated restore path.
/// Fresh submissions must wait until this installation owns the disk.
pub fn on_node(store: Arc<Store>) -> Result<Arc<dyn Hook>, store::Error> {
    let mut intake = prepared(store, TIMEOUT)?;
    intake.installed = true;
    Ok(start(intake))
}

fn start(intake: Intake) -> Arc<dyn Hook> {
    let intake = Arc::new(intake);
    // Envelopes waiting for their wave, and soaking, move on their own.
    let waves = Arc::clone(&intake);
    thread::spawn(move || {
        loop {
            thread::sleep(WAVES);
            waves.tick();
        }
    });
    // Intents past their lifetime go.
    let sweeper = Arc::clone(&intake);
    thread::spawn(move || {
        loop {
            thread::sleep(SWEEP);
            let _one = sweeper.applies.lock().unwrap_or_else(|p| p.into_inner());
            sweeper.store.expire(None);
        }
    });
    intake
}

/// A refused origin cannot produce an accepted request or a receipt.
fn refused_origin(why: impl ToString) -> (bool, Vec<Verdict>) {
    (
        false,
        vec![Verdict {
            document: String::new(),
            rejection: Some(why.to_string()),
        }],
    )
}

impl Hook for Intake {
    fn apply(&self, text: &str, base: Option<&Base>, caller: &Caller) -> (bool, Vec<Verdict>) {
        let application = match Application::direct(&self.store, caller.clone()) {
            Ok(application) => application,
            Err(why) => return refused_origin(why),
        };
        // Local callers ask only whether admission occurred.
        match self.take(text, base, application) {
            Admission::Accepted((rows, _)) => (true, rows),
            Admission::AwaitingPublication((rows, _)) => {
                eprintln!("{}", store::client::PENDING);
                (true, rows)
            }
            Admission::Refused(rows) => (false, rows),
        }
    }

    fn submit(&self, text: &str, base: Option<&Base>, application: Application) -> Admission {
        self.take(text, base, application)
    }

    /// Each kept apply's signature checked on its own, with its parent; an
    /// unsigned one a signing node refuses, such as a break-glass edit,
    /// passed over and said so; then all of them merged, in order, into
    /// the config in force, and that judged once, as one apply, so owners
    /// judge the config the node had, never a state between. It's no new
    /// change: the history and the slots hold each apply already.
    fn restore(&self, kept: &[store::server::Kept], caller: &Caller) -> (bool, Vec<Verdict>) {
        let replay = match Application::direct(
            &self.store,
            Caller {
                signed: None,
                replays: true,
                ..caller.clone()
            },
        ) {
            Ok(replay) => replay,
            Err(why) => return refused_origin(why),
        };
        let mut count = self
            .applies
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let number = match self.begin(&mut count) {
            Ok(turn) => turn.number(),
            Err(why) => return refused_origin(why),
        };
        let sensitive = self.store.sensitive();
        let mut config: std::collections::BTreeMap<String, Document> = documents(&self.store, None)
            .into_iter()
            .map(|d| (d.id(), d))
            .collect();
        let mut passed = Vec::new();
        let mut signers = Vec::new();
        let mut issuers = BTreeMap::new();
        let mut verified = Vec::new();
        // The envelopes' heads, rebuilt in order as the kept applies come.
        let mut held = envelope::Node::new(&self.me().unwrap_or_default(), &[]);
        let pass = |passed: &mut Vec<Verdict>, why: String| {
            passed.push(Verdict {
                document: String::new(),
                rejection: Some(format!("a kept apply was passed over: {why}")),
            });
        };
        for apply in kept {
            let one = Caller {
                signed: apply.signed.clone(),
                ..caller.clone()
            };
            let (signer, issuer) = match self.signer(&apply.text, apply.base.as_ref(), &one) {
                Ok(verified) => verified,
                Err(why) => {
                    pass(&mut passed, why);
                    continue;
                }
            };
            let Ok(documents) = parse(&apply.text) else {
                pass(&mut passed, "its documents don't parse".to_owned());
                continue;
            };
            // An envelope's serial: its head moves on, and what the serial
            // before held that this one doesn't goes.
            if let Some(signed) = &apply.signed
                && let Some(text) = &signed.envelope
            {
                let Ok(header) = envelope::Header::parse(text) else {
                    pass(&mut passed, "its envelope header doesn't hold".to_owned());
                    continue;
                };
                if signer.as_ref().is_some_and(|by| by != &header.signer) {
                    pass(
                        &mut passed,
                        "its envelope names a different signer".to_owned(),
                    );
                    continue;
                }
                // Whether an envelope's one document is an intent is its
                // owner's to say: until it has claimed the type, wait, as a
                // restore waits for every owner, so an intent never joins
                // the config.
                if let [document] = documents.as_slice()
                    && self
                        .store
                        .intent(&Collection::new(&document.namespace, &document.r#type()))
                        .is_none()
                {
                    return (
                        false,
                        vec![Verdict {
                            document: document.id(),
                            rejection: Some(format!(
                                "envelope {}'s {} isn't claimed yet: waiting for its owner",
                                header.name,
                                document.r#type()
                            )),
                        }],
                    );
                }
                // Kept content is the content its header names, or none,
                // where the node was outside its audience.
                if !apply.text.is_empty()
                    && envelope::Digest::of(apply.text.as_bytes()) != header.content
                {
                    pass(
                        &mut passed,
                        format!(
                            "envelope {}'s kept content isn't what its header names",
                            header.name
                        ),
                    );
                    continue;
                }
                let before = held
                    .live
                    .heads
                    .get(&header.name)
                    .map(|head| head.records.clone())
                    .unwrap_or_default();
                let mut next = held.clone();
                envelope::step(
                    &mut next,
                    envelope::Event::Restore {
                        header: header.clone(),
                        content: content_of(
                            header.content,
                            &documents,
                            |d| self.permanent(&d.r#type()),
                            |d| self.is_intent(d),
                        ),
                    },
                    &Checked,
                );
                if next.saved.heads.get(&header.name).map(|h| h.header) != Some(header.digest()) {
                    pass(
                        &mut passed,
                        format!(
                            "envelope {} serial {} is older than the one kept before it",
                            header.name, header.serial
                        ),
                    );
                    continue;
                }
                for id in before
                    .iter()
                    .filter(|id| !next.live.records.contains_key(*id))
                {
                    config.remove(id);
                }
                held = next;
                verified.push((
                    header,
                    text,
                    &apply.text,
                    Seal {
                        signed: signed.clone(),
                        issuer: issuer.clone(),
                    },
                ));
                // An intent ran when it was applied: it joins no config.
                if documents.len() == 1 && self.is_intent(&documents[0]) {
                    continue;
                }
            }
            signers.extend(signer);
            // An emptied namespace.
            if documents.is_empty() {
                if let Some(namespace) = apply.base.as_ref().and_then(|b| b.namespace.as_deref()) {
                    config.retain(|_, d| d.namespace != namespace);
                }
                continue;
            }
            for document in documents {
                if document.delete {
                    config.remove(&document.id());
                    continue;
                }
                let mut document = document.clone();
                if let Some(names) = sensitive.of(&document.namespace, &document.r#type()) {
                    let in_force = config.get(&document.id()).map(|d| &d.spec);
                    match keep_sensitive(&document.spec, in_force, names, "spec") {
                        Ok(kept) => document.spec = kept,
                        Err(why) => {
                            pass(&mut passed, format!("{}: {why}", document.id()));
                            continue;
                        }
                    }
                }
                issuers.insert(document.id(), issuer.clone());
                config.insert(document.id(), document);
            }
        }
        if config.is_empty() {
            return (true, passed);
        }
        let text = config
            .values()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("---\n");
        let (mut intent, mut signer) = (None, Some(signers.join(", ")));
        let (taken, mut verdicts) = self.decide(
            number,
            &text,
            None,
            Origin::Restore(replay, issuers),
            &mut intent,
            &mut signer,
        );
        if taken {
            for name in held.saved.heads.keys() {
                let applies = held
                    .headers
                    .get(&held.saved.heads[name].header)
                    .is_some_and(|h| h.lists(&held.me) && !h.except.contains(&held.me));
                self.set(
                    name,
                    if applies { "soaking" } else { "applied" },
                    None,
                    None,
                );
                self.publish(&held, name);
            }
            // Only a verified apply may supply the saved signature and
            // content. A rejected copy can name the same header digest.
            for (header, text, content, seal) in verified {
                if held.saved.heads.get(&header.name).map(|h| h.header) == Some(header.digest()) {
                    self.forward(text, &seal.signed);
                    self.seals
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .insert(header.digest(), seal);
                    if !content.is_empty() {
                        self.texts
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .insert(header.content, content.clone());
                        self.hold(header.content, content);
                    }
                }
            }
            self.prune(&held);
            *self.envelopes.lock().unwrap_or_else(|p| p.into_inner()) = held;
        }
        verdicts.extend(passed);
        (taken, verdicts)
    }
    fn config(&self, scope: store::server::EditScope<'_>) -> String {
        render(scope.records())
    }
}

impl Intake {
    fn writable(&self) -> bool {
        !self.installed || crate::persistence::admits(&self.store)
    }

    /// Takes an apply, one at a time, and records what took for the
    /// history (`APPLIED`).
    fn take(&self, text: &str, base: Option<&Base>, application: Application) -> Admission {
        let mut count = self
            .applies
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Delivery can take time. Check the authority for this new work
        // only after any earlier evidence has reached the readers.
        let delivered = self.deliver(&mut count);
        if !application.current(&self.store) {
            return Admission::Refused(refused_origin("the delegation is no longer current").1);
        }
        if !delivered {
            return Admission::Refused(refused_origin(publication::WAITING).1);
        }
        if !self
            .store
            .lifecycle()
            .admits(protocol::upgrade::lifecycle::Work::Change)
        {
            return Admission::Refused(refused_origin("a node transition is in progress").1);
        }
        // An in-process retry can acknowledge a setting already in force.
        // It has no authority to introduce a change, replay an action or
        // submit a signed envelope. Recovery enters through restore, with
        // the original issuer for each setting.
        if application.caller().replays {
            let current = documents(&self.store, None);
            if base.is_none()
                && application.caller().signed.is_none()
                && let Ok(settings) = parse(text)
                && !settings.is_empty()
                && settings.iter().all(|setting| current.contains(setting))
            {
                return Admission::Accepted((
                    settings
                        .into_iter()
                        .map(|d| Verdict {
                            document: d.id(),
                            rejection: None,
                        })
                        .collect(),
                    None,
                ));
            }
            return Admission::Refused(
                refused_origin("a retry can only confirm active settings").1,
            );
        }
        if !self.writable() {
            return Admission::Refused(refused_origin(crate::persistence::WAITING).1);
        }
        // History needs the description after the application is consumed.
        // It cannot use that description to recreate a delegation.
        let caller = application.caller().clone();
        let turn = match count.begin() {
            Ok(turn) => turn,
            Err(why) => return Admission::Refused(refused_origin(publication::blocked(why)).1),
        };
        let number = turn.number();
        let mut intent = None;
        let applied =
            if let Some(header) = caller.signed.as_ref().and_then(|s| s.envelope.as_deref()) {
                match self.envelope(number, header, text, &caller, base) {
                    Ok(change) => change,
                    Err(rows) => return Admission::Refused(rows),
                }
            } else {
                let mut signer = None;
                let (taken, verdicts) = self.decide(
                    number,
                    text,
                    base,
                    Origin::Live(application),
                    &mut intent,
                    &mut signer,
                );
                if !taken {
                    return Admission::Refused(verdicts);
                }
                // History keeps the address. Only the live caller receives
                // the evidence for this particular admission.
                let address = intent.as_ref().map(|receipt| {
                    let key = receipt.request();
                    key.to_string()
                });
                let preview = Preview {
                    caller: &caller,
                    signer: signer.as_deref(),
                    body: text,
                    base,
                };
                let evidence = self.evidence(preview, &verdicts, address);
                Applied {
                    verdicts,
                    evidence,
                    due: None,
                }
            };
        let answer = (applied.verdicts, intent);
        if self.deliver(turn.record(applied.evidence, applied.due)) {
            Admission::Accepted(answer)
        } else {
            Admission::AwaitingPublication(answer)
        }
    }

    /// Who signed `text`, for `caller`: nobody needs to on a node without a
    /// config CA; on one with, the signature must be good and its signer
    /// the config CA's, but for break-glass recovery at the console, the
    /// audited exception, once recovery was opened this boot.
    fn signer(
        &self,
        text: &str,
        base: Option<&Base>,
        caller: &Caller,
    ) -> Result<(Option<String>, Issuer), String> {
        if !self.signing {
            return Ok((None, Issuer::applier(caller)));
        }
        if caller.console && self.recovered() {
            return Ok((
                Some("break-glass recovery at the console".to_owned()),
                Issuer::applier(caller),
            ));
        }
        let Some(signed) = &caller.signed else {
            return Err(
                "this node takes only signed config: sign it with a signer its config CA issued"
                    .to_owned(),
            );
        };
        let name =
            store::client::Client::connect_waiting(store::TRUST_SOCKET, Duration::from_secs(5))
                .map_err(|err| format!("reaching trust: {err}"))?
                .verify_config(
                    // An envelope's signature is over its header, which
                    // names the documents by SHA-256 and chains by serial
                    // in place of a parent.
                    signed
                        .envelope
                        .clone()
                        .unwrap_or_else(|| {
                            store::signed(
                                base.map(|base| base.parent.as_str()),
                                base.and_then(|base| base.namespace.as_deref()),
                                text,
                            )
                        })
                        .as_bytes(),
                    &signed.signature,
                    &signed.signer,
                )
                .map_err(|err| format!("the config's signature doesn't hold: {err}"))?;
        // A signer signs only what its certificate permits: `w` on each
        // document's type, as a person's certificate says what they apply.
        let held = release::der(&signed.signer)
            .map(|der| pki::signer_permissions(&der))
            .unwrap_or_default();
        if let Ok(documents) = parse(text)
            && let Some((document, letter)) = documents.iter().find_map(|document| {
                let (letter, class) = self.letter(document);
                (!pki::may(&held, letter, &document.r#type(), class)).then_some((document, letter))
            })
        {
            let r#type = document.r#type();
            if let Some(sender) = &caller.permissions
                && !pki::may(sender, 'r', &r#type, pki::Class::Config)
                && !pki::may(sender, 'x', &r#type, pki::Class::Intent)
            {
                return Err(unseen(sender, document));
            }
            return Err(format!(
                "the signer {name} may not sign this: signing {type} needs {letter} on it, such as {letter}:{}: this caller holds {}",
                document.namespace,
                held_by(&held)
            ));
        }
        Ok((Some(name), Issuer::signer(held)))
    }

    /// Check the signed envelope before its contents reach their owners.
    /// A delayed action travels with the evidence that must precede it.
    fn envelope(
        &self,
        number: u64,
        header_text: &str,
        content: &str,
        caller: &Caller,
        base: Option<&Base>,
    ) -> Result<Applied, Vec<Verdict>> {
        let refuse = |why: String| Err(refused_origin(why).1);
        let header = match envelope::Header::parse(header_text) {
            Ok(header) => header,
            Err(why) => return refuse(format!("the envelope's header doesn't hold: {why}")),
        };
        let name = header.name.clone();
        // Whether its content applies here: this node is in its signed
        // list, as cluster.Self.v1.state names it (R4), and not excepted.
        let me = self.me();
        if header.members.is_some() && me.is_none() {
            return refuse(format!(
                "envelope {name} lists its members, and this node doesn't know its own name yet: no Member document pins its key"
            ));
        }
        let me = me.unwrap_or_default();
        let listed = header.members.as_ref().is_none_or(|m| m.contains(&me));
        let applies = listed && !header.except.contains(&me);
        if listed
            && !content.is_empty()
            && envelope::Digest::of(content.as_bytes()) != header.content
        {
            return refuse(format!(
                "envelope {name} names content {}, and what came isn't it",
                header.content
            ));
        }
        // Kept where the node is listed, excepted too: the values an
        // `except:` released stay the node's across a reboot, and a
        // restore, before the node knows its name, holds them for the
        // envelope until it does (`Event::Named`). Outside the list, the
        // header alone (I8).
        let kept = if listed { content } else { "" };
        let content = if applies { content } else { "" };
        // A header may come alone, for a node that was away to walk from
        // its head to a later serial; its content comes with that serial.
        let alone = content.is_empty();
        let documents = match parse(content) {
            Ok(documents) if !documents.is_empty() || !applies || alone => documents,
            Ok(_) => return refuse(format!("envelope {name} carries no documents")),
            Err(why) => return refuse(format!("envelope {name}'s documents don't parse: {why}")),
        };
        if let Some(document) = documents.iter().find(|d| d.delete) {
            return refuse(format!(
                "envelope {name} deletes {}: an envelope sets documents, and one a serial leaves out goes",
                document.id()
            ));
        }
        // Config documents, or exactly one intent (R17).
        if documents.iter().any(|d| self.is_intent(d)) && documents.len() != 1 {
            return refuse(format!(
                "envelope {name} carries an intent among other documents: an envelope carries config documents or exactly one intent"
            ));
        }
        // A member of the cluster carries it as a courier: its Member
        // document lets it (`x:config.Envelope`), and the signer's
        // permissions, checked below, authorize the documents.
        if caller.member.is_some()
            && !caller.permissions.as_ref().is_none_or(|permissions| {
                pki::may(permissions, 'x', "config.Envelope.v1", pki::Class::Intent)
            })
        {
            return refuse(format!(
                "carrying envelope {name} needs x:config.Envelope in this member's Member document"
            ));
        }
        // Nothing sensitive travels in an envelope (decision 28).
        let sensitive = self.store.sensitive();
        if let Some((document, field)) = documents.iter().find_map(|d| {
            let names = sensitive.of(&d.namespace, &d.r#type())?;
            let rendered = crate::yaml::render(&d.spec);
            names
                .iter()
                .find(|n| {
                    rendered
                        .lines()
                        .any(|l| l.trim_start().starts_with(&format!("{n}:")))
                })
                .map(|n| (d.id(), n.clone()))
        }) {
            return refuse(format!(
                "envelope {name} carries {document}'s sensitive field {field}: an envelope carries nothing sensitive"
            ));
        }
        // Anyone else who delivers it may change what it changes, as any
        // applier.
        if caller.member.is_none()
            && let Some(permissions) = &caller.permissions
            && let Some((document, letter)) = documents.iter().find_map(|d| {
                let (letter, class) = self.letter(d);
                (!pki::may(permissions, letter, &d.r#type(), class)).then_some((d, letter))
            })
        {
            return refuse(unpermitted(permissions, document, letter));
        }
        // Signed by a signer the config CA issued, who may sign each
        // document, and named in the header.
        let issuer = match self.signer(content, None, caller) {
            Ok((Some(by), _)) if by != header.signer => {
                return refuse(format!(
                    "envelope {name} was signed by {by}, and its header names {}",
                    header.signer
                ));
            }
            Ok((_, issuer)) => issuer,
            Err(why) => return refuse(why),
        };
        if let Some(why) = documents
            .iter()
            .find_map(|document| issuer.refusal(self, document))
        {
            return refuse(why);
        }
        if let Some(why) = self.unkept(content, caller) {
            return refuse(why);
        }
        if let Some(soak) =
            Some(&header.soak).filter(|soak| crate::duration::seconds(soak).is_none())
        {
            return refuse(format!(
                "envelope {name}'s soak {soak} isn't a duration, such as 30s, 10m or 1h"
            ));
        }
        let Some(signed) = &caller.signed else {
            return refuse("an envelope needs a signed header".to_owned());
        };
        let seal = Seal {
            signed: signed.clone(),
            issuer,
        };
        if applies && !alone {
            self.texts
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(header.content, content.to_owned());
        }
        // The rules: does this serial follow the head, and may it take the
        // records it sets.
        let held = self.seeded(&me);
        let mut node = held.clone();
        let facts = Checked;
        let mut out = envelope::step(&mut node, envelope::Event::Header(header.clone()), &facts);
        // A content wanted at the header that came with it isn't wanted.
        if applies && !alone {
            out.retain(|o| *o != envelope::Output::Fetch(header.content));
        }
        // The content, only where it applies and is what the header names:
        // the rules hold it by that digest.
        if applies && !alone {
            out.extend(envelope::step(
                &mut node,
                envelope::Event::Content(content_of(
                    header.content,
                    &documents,
                    |d| self.permanent(&d.r#type()),
                    |d| self.is_intent(d),
                )),
                &facts,
            ));
        }
        if let Some(why) = out.iter().find_map(|o| match o {
            envelope::Output::Refused { why, .. } => Some(why.clone()),
            _ => None,
        }) {
            return refuse(format!("envelope {name} is refused: {why}"));
        }
        // Its content isn't here: the header, verified, is kept to walk by.
        if node.unsaved.is_none()
            && let Some(wanted) = out.iter().find_map(|o| match o {
                envelope::Output::Fetch(digest) => Some(*digest),
                _ => None,
            })
        {
            self.envelopes
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .headers
                .extend(node.headers.clone());
            if let Some(signed) = &caller.signed {
                self.forward(header_text, signed);
            }
            return refuse(format!(
                "envelope {name} serial {} is kept, waiting for its content {wanted}",
                header.serial
            ));
        }
        // Waiting for its wave: kept, with its content, to apply once the
        // members ahead of this node are proven.
        if let Some(on) = out.iter().find_map(|o| match o {
            envelope::Output::Waiting { on, .. } => Some(on.clone()),
            _ => None,
        }) {
            self.seals
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(header.digest(), seal);
            {
                let mut envelopes = self.envelopes.lock().unwrap_or_else(|p| p.into_inner());
                envelopes.headers.extend(node.headers.clone());
                envelopes.contents.extend(node.contents.clone());
            }
            self.set(
                &name,
                "waiting",
                Some(format!("ahead of it: {}", on.join(", "))),
                Some(header.clone()),
            );
            self.publish(&held, &name);
            // Its header and content go on to the members ahead, which may
            // not have them: the content only where it applies (I8).
            if let Some(signed) = &caller.signed {
                self.forward(header_text, signed);
            }
            if applies && !alone {
                self.hold(header.content, content);
            }
            return refuse(format!(
                "envelope {name} serial {} is kept, waiting for its wave: ahead of it, {}",
                header.serial,
                on.join(", ")
            ));
        }
        if node.unsaved.as_deref() != Some(name.as_str()) {
            let at = held.live.heads.get(&name).map_or(0, |head| head.serial);
            return refuse(format!(
                "envelope {name} is at serial {at} here: serial {} doesn't follow it",
                header.serial
            ));
        }
        let preview = Preview {
            caller,
            signer: Some(&header.signer),
            body: kept,
            base,
        };
        let result = self.finish(
            number,
            &held,
            node,
            &name,
            &seal,
            Delivery::Submitted(preview),
        );
        if let Err(verdicts) = &result {
            self.set(
                &name,
                "failed",
                Some(refusal(verdicts)),
                Some(header.clone()),
            );
            self.publish(&held, &name);
        }
        result
    }

    /// Applies envelope `name`'s serial the rules committed on `node`,
    /// from `held`, through the owners: its content, where it applies, and
    /// the deletion of each record the serial before held that the rules
    /// took out. Return the evidence and any deferred action together.
    fn finish(
        &self,
        number: u64,
        held: &envelope::Node,
        mut node: envelope::Node,
        name: &str,
        seal: &Seal,
        delivery: Delivery<'_>,
    ) -> Result<Applied, Vec<Verdict>> {
        let head = node.live.heads[name].clone();
        let header = node.headers[&head.header].clone();
        let applies = header.lists(&node.me) && !header.except.contains(&node.me);
        let content = if applies {
            self.texts
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&header.content)
                .cloned()
                .unwrap_or_default()
        } else {
            String::new()
        };
        let before: BTreeSet<String> = held
            .live
            .heads
            .get(name)
            .map(|head| head.records.clone())
            .unwrap_or_default();
        let reject = |why: String| Err(refused_origin(why).1);
        // The owner can change its declaration while a wave is waiting.
        // Check the current behavior and every nested grant with the
        // original issuer's rights, before anything is recorded as run.
        let Ok(documents) = parse(&content) else {
            return reject("the envelope's content no longer parses".to_owned());
        };
        if let Some(why) = documents
            .iter()
            .find_map(|document| seal.check(self, document))
        {
            return reject(why);
        }
        let intent = match documents.as_slice() {
            [document] if self.is_intent(document) => {
                let caller = seal.caller(format!(
                    "envelope {name} serial {}, signed by {}",
                    header.serial, header.signer
                ));
                match Application::direct(&self.store, caller) {
                    Ok(application) => Some((document.clone(), application)),
                    Err(why) => return reject(why.to_string()),
                }
            }
            _ if documents.iter().any(|d| self.is_intent(d)) => {
                return reject(
                    "an envelope carries config documents or exactly one intent".to_owned(),
                );
            }
            _ => None,
        };
        // What the rules left in force decides: a released record stays.
        let mut text = if intent.is_some() {
            String::new()
        } else {
            content.trim_end().to_owned()
        };
        for id in before
            .iter()
            .filter(|id| !node.live.records.contains_key(*id))
        {
            if let Ok(deletion) = Document::deletion(id) {
                if !text.is_empty() {
                    text.push_str("\n---\n");
                }
                text.push_str(&deletion.to_string());
            }
        }
        // A courier keeps exactly what the audience permits. A delayed
        // wave records the content recovered from its verified header.
        let preview = match delivery {
            Delivery::Submitted(preview) => preview,
            Delivery::Wave(caller) => Preview {
                caller,
                signer: Some(&header.signer),
                body: &content,
                base: None,
            },
        };
        // Excepted, nothing changes but who holds the records.
        let (taken, verdicts) = if text.is_empty() {
            if let Err(why) = preview.unchanged(&self.store) {
                return reject(why.to_owned());
            }
            (true, Vec::new())
        } else {
            self.run(number, &text, Some(preview))
        };
        if !taken {
            return Err(verdicts);
        }
        let saved = envelope::step(&mut node, envelope::Event::Save, &Checked);
        let due = intent
            .filter(|_| {
                saved
                    .iter()
                    .any(|o| matches!(o, envelope::Output::Run { .. }))
            })
            .map(|(document, application)| (document, application, self.generation()));
        let phase = if applies { "soaking" } else { "applied" };
        self.set(name, phase, None, None);
        self.publish(&node, name);
        self.forward(&header.encode(), &seal.signed);
        if applies {
            self.hold(header.content, &content);
        }
        self.prune(&node);
        *self.envelopes.lock().unwrap_or_else(|p| p.into_inner()) = node;
        let evidence = self.evidence(preview, &verdicts, None);
        Ok(Applied {
            verdicts,
            evidence,
            due,
        })
    }

    /// Envelope `name` stands at `phase` here, for `why`, about `target`
    /// when that isn't the head.
    fn set(&self, name: &str, phase: &str, why: Option<String>, target: Option<envelope::Header>) {
        self.progress
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                name.to_owned(),
                Progress {
                    phase: phase.to_owned(),
                    why,
                    target,
                    since: None,
                },
            );
    }

    /// Moves envelopes on without an apply: a serial waiting for its wave
    /// applies once every member ahead of this node has a verified
    /// `phase=ready` (`cluster.Result.v1.state`, R14), and a head soaking
    /// turns ready once the node's own readiness has held for its soak, by
    /// its own clock (R15).
    fn tick(&self) {
        let mut count = self.applies.lock().unwrap_or_else(|p| p.into_inner());
        if !self.writable() || !self.deliver(&mut count) {
            return;
        }
        let me = self.me().unwrap_or_default();
        let held = self.seeded(&me);
        let mut node = held.clone();
        for record in self.store.list(&Collection::of(RESULT)) {
            let read = store::Read::of(&record.spec);
            let field = |key: &str| read.get(key).map(str::to_owned);
            if field("phase").as_deref() == Some("ready")
                && let (Some(member), Some(content)) = (
                    field("member"),
                    field("content").and_then(|c| envelope::Digest::parse(&c)),
                )
                && !node.proven.contains(&(member.clone(), content))
            {
                envelope::step(
                    &mut node,
                    envelope::Event::Proven { member, content },
                    &Checked,
                );
            }
        }
        if let Some(name) = node.unsaved.clone() {
            let Ok(turn) = count.begin() else { return };
            let number = turn.number();
            let head = node.live.heads[&name].clone();
            let header = &node.headers[&head.header];
            let Some(seal) = self
                .seals
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&head.header)
                .cloned()
            else {
                self.set(
                    &name,
                    "failed",
                    Some("missing authority for the waiting envelope".to_owned()),
                    Some(header.clone()),
                );
                self.publish(&held, &name);
                return;
            };
            let mut caller = seal.caller(format!("envelope {name}, its wave come"));
            caller.signed = Some(seal.signed.clone());
            match self.finish(number, &held, node, &name, &seal, Delivery::Wave(&caller)) {
                Ok(applied) => {
                    if !self.deliver(turn.record(applied.evidence, applied.due)) {
                        return;
                    }
                }
                Err(verdicts) => {
                    let progress = self
                        .progress
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .get(&name)
                        .cloned();
                    self.set(
                        &name,
                        "failed",
                        Some(refusal(&verdicts)),
                        progress.and_then(|p| p.target),
                    );
                    self.publish(&held, &name);
                }
            }
        } else {
            self.envelopes
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .proven
                .extend(node.proven);
        }
        drop(count);
        self.soak();
    }

    /// Each head soaking: ready once `node/ready` has held for its soak.
    fn soak(&self) {
        let ready = self
            .store
            .conditions(Some("node"))
            .iter()
            .any(|c| c.name == "ready" && c.status);
        let node = self
            .envelopes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        for (name, head) in &node.saved.heads {
            let Some(header) = node.headers.get(&head.header) else {
                continue;
            };
            // Put back at boot before the node knew its name, as the kept
            // applies are, a head that lists it was said `applied`: once
            // the name is known, it soaks as it would have.
            let unnamed = !node.me.is_empty()
                && header.lists(&node.me)
                && !header.except.contains(&node.me)
                && self
                    .progress
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(name)
                    .is_some_and(|p| p.phase == "applied");
            if unnamed {
                self.set(name, "soaking", None, None);
                self.publish(&node, name);
            }
            // An intent's envelope soaks once its intent is done, as its
            // owner answers: an upgrade's once the new slot committed. A
            // failed one, such as an upgrade gone back to the old slot,
            // fails the envelope.
            let intent = node
                .contents
                .get(&head.content)
                .and_then(|c| c.intent.clone());
            if let Some(r#type) = &intent {
                match self.answer(r#type, name, head.serial) {
                    Some((phase, _)) if phase == "done" => {}
                    Some((phase, why)) if phase == "failed" => {
                        let soaking = self
                            .progress
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .get(name)
                            .is_some_and(|p| p.phase == "soaking");
                        if soaking {
                            let why = why.unwrap_or_else(|| format!("{type} failed"));
                            self.set(name, "failed", Some(why), None);
                            self.publish(&node, name);
                        }
                        continue;
                    }
                    // Still running, or not answered yet.
                    _ => {
                        if let Some(standing) = self
                            .progress
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .get_mut(name)
                        {
                            standing.since = None;
                        }
                        continue;
                    }
                }
            }
            let soak = crate::duration::seconds(&header.soak).unwrap_or(u64::MAX);
            let done = {
                let mut progress = self.progress.lock().unwrap_or_else(|p| p.into_inner());
                let Some(standing) = progress.get_mut(name).filter(|p| p.phase == "soaking") else {
                    continue;
                };
                if !ready {
                    standing.since = None;
                    continue;
                }
                let since = *standing.since.get_or_insert_with(Instant::now);
                let done = since.elapsed() >= Duration::from_secs(soak);
                if done {
                    standing.phase = "ready".to_owned();
                }
                done
            };
            if done {
                let mut envelopes = self.envelopes.lock().unwrap_or_else(|p| p.into_inner());
                envelope::step(
                    &mut envelopes,
                    envelope::Event::Soaked { name: name.clone() },
                    &Checked,
                );
                let snapshot = envelopes.clone();
                drop(envelopes);
                self.publish(&snapshot, name);
            }
        }
    }

    /// `header_text` and its signature as `config.Header.v1.state`, for a
    /// member to forward to one that hasn't got it.
    fn forward(&self, header_text: &str, signed: &store::server::Signed) {
        let mut lines = vec![(crate::field!(KEPT_HEADER, "header"), header_text.to_owned())];
        let hex: String = signed
            .signature
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        lines.push((crate::field!(KEPT_HEADER, "signature"), hex));
        lines.push((crate::field!(KEPT_HEADER, "signer"), signed.signer.clone()));
        let spec = KEPT_HEADER.write(&lines, "kernel");
        let digest = envelope::Digest::of(header_text.as_bytes()).to_string();
        self.put(&Key::of(HEADER, &digest), spec);
    }

    /// The content `digest` names, as `config.Content.v1.state`, held only
    /// where it applied.
    fn hold(&self, digest: envelope::Digest, content: &str) {
        let lines = [(crate::field!(HELD_CONTENT, "content"), content.to_owned())];
        let spec = HELD_CONTENT.write(&lines, "kernel");
        self.put(&Key::of(CONTENT, &digest.to_string()), spec);
    }

    /// Takes away the headers `node` no longer keeps, and the contents no
    /// head names.
    fn prune(&self, node: &envelope::Node) {
        let headers: BTreeSet<String> = node.headers.keys().map(ToString::to_string).collect();
        // Each head's content, and each serial's waiting for its wave.
        let mut contents: BTreeSet<String> = node
            .saved
            .heads
            .values()
            .map(|head| head.content.to_string())
            .collect();
        contents.extend(
            self.progress
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .values()
                .filter(|p| p.phase == "waiting")
                .filter_map(|p| p.target.as_ref().map(|t| t.content.to_string())),
        );
        for (r#type, keep) in [(HEADER, &headers), (CONTENT, &contents)] {
            for record in self.store.list(&Collection::new(NAMESPACE, r#type)) {
                if !keep.contains(&record.key.id) {
                    let _ = self.store.delete(self.writer, &record.key, record.version);
                }
            }
        }
    }

    /// Writes `spec` at `key`, which this intake owns.
    fn put(&self, key: &Key, spec: store::Written) {
        let written = match self.store.get(key) {
            Some(old) if old.spec == spec.to_bytes() => Ok(()),
            Some(old) => self
                .store
                .update(self.writer, key, old.version, spec)
                .map(drop),
            None => self.store.create(self.writer, key.clone(), spec).map(drop),
        };
        if let Err(err) = written {
            println!("state: publishing {key} failed: {err}");
        }
    }

    /// Runs the envelope intent due, as any intent is asked for, once its
    /// apply is saved: then a reboot it causes, such as an upgrade's,
    /// comes back knowing it ran, and never runs it twice (R17, R19, I6).
    /// On a node that keeps no config, there's nothing to wait for.
    fn run_due(&self, number: u64, (document, application, before): Due) {
        let requester = application.caller().requester.clone();
        if let Some(before) = before {
            let deadline = Instant::now() + SAVED;
            while self.generation().is_none_or(|now| now <= before) {
                if Instant::now() >= deadline {
                    println!(
                        "state: {} didn't run {}: its apply wasn't saved, so a reboot would forget it ran",
                        requester,
                        document.r#type()
                    );
                    return;
                }
                thread::sleep(POLL);
            }
        }
        // The envelope already passed the size check before publication.
        let (taken, verdicts, _) = self.ask(number, &document, application, None);
        if !taken {
            println!(
                "state: {}'s intent {} was refused: {}",
                requester,
                document.r#type(),
                refusal(&verdicts)
            );
        }
    }

    /// The generation of the config kept on the state partition, as the
    /// config program says (`config.Saved.v1.state`), if it keeps
    /// any.
    fn generation(&self) -> Option<u64> {
        let record = self
            .store
            .get(&Key::new(NAMESPACE, "config.Saved.v1.state", crate::ONLY))?;
        store::Read::of(&record.spec)
            .get("generation")?
            .parse()
            .ok()
    }

    /// The answer to envelope `name`'s intent at `serial`, as its owner
    /// writes it (`<type>.state`), found by the `requester=` every answer
    /// carries: its phase, and reason. Its owner keeps it across a reboot
    /// the intent causes; until it's back, there's none, which is running.
    fn answer(&self, r#type: &str, name: &str, serial: u64) -> Option<(String, Option<String>)> {
        let namespace = store::names::namespace(r#type);
        let requester = format!("envelope {name} serial {serial},");
        let spec = self
            .store
            .list(
                &self
                    .store
                    .result_collection(&Collection::new(namespace, r#type))?,
            )
            .into_iter()
            .map(|record| store::Read::of(&record.spec))
            .find(|read| {
                read.get("requester")
                    .is_some_and(|by| by.starts_with(&requester))
            })?;
        let field = |key: &str| spec.get(key).map(str::to_owned);
        Some((field("phase")?, field("reason")))
    }

    /// The letter applying `document` takes, and its class: `w` on
    /// config, `x` on an intent.
    fn letter(&self, document: &Document) -> (char, pki::Class) {
        if self.is_intent(document) {
            ('x', pki::Class::Intent)
        } else {
            ('w', pki::Class::Config)
        }
    }

    /// Each record an envelope holds, by its ID, with the envelope's name.
    fn enveloped(&self) -> BTreeMap<String, String> {
        let envelopes = self.envelopes.lock().unwrap_or_else(|p| p.into_inner());
        envelopes
            .live
            .heads
            .iter()
            .flat_map(|(name, head)| {
                head.records
                    .iter()
                    .map(move |id| (id.clone(), name.clone()))
            })
            .collect()
    }

    /// This node's member name, as the cluster's members program found it
    /// by its own key (`cluster.Self.v1.state`, `name=`).
    fn me(&self) -> Option<String> {
        let record = self.store.get(&Key::only("cluster.Self.v1.state"))?;
        store::Read::of(&record.spec).get("name").map(str::to_owned)
    }

    /// The envelopes as the node holds them, with every config record no
    /// envelope holds as the node's own, at its spec now, so the rules see
    /// what an envelope would take (R7, R8); a release mark stays until a
    /// local apply changes the record (R9).
    fn seeded(&self, me: &str) -> envelope::Node {
        let mut node = {
            let mut envelopes = self.envelopes.lock().unwrap_or_else(|p| p.into_inner());
            if !me.is_empty() && envelopes.me != me {
                envelope::step(
                    &mut envelopes,
                    envelope::Event::Named { me: me.to_owned() },
                    &Checked,
                );
            }
            envelopes.clone()
        };
        node.me = me.to_owned();
        let config: BTreeMap<String, String> = documents(&self.store, None)
            .into_iter()
            .map(|d| (d.id(), d.to_string()))
            .collect();
        for saved in [&mut node.saved, &mut node.live] {
            saved.records.retain(|id, record| {
                matches!(record.authority, Some(envelope::Authority::Envelope(_)))
                    || config.get(id) == Some(&record.spec)
            });
            for (id, spec) in &config {
                saved
                    .records
                    .entry(id.clone())
                    .or_insert_with(|| envelope::Record {
                        spec: spec.clone(),
                        authority: Some(envelope::Authority::Node),
                        release: None,
                        overridden: false,
                    });
            }
        }
        node
    }

    /// Envelope `name`'s head on `node`, as `config.Envelope.v1.state`,
    /// and where it stands: `phase`, `why`, and the serial it's about when
    /// that isn't the head (`target-serial`, `target-header`,
    /// `target-content`).
    fn publish(&self, node: &envelope::Node, name: &str) {
        let progress = self
            .progress
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(name)
            .cloned()
            .unwrap_or_default();
        let mut lines = Vec::new();
        if let Some(head) = node.saved.heads.get(name) {
            let signer = node
                .headers
                .get(&head.header)
                .map(|h| h.signer.clone())
                .unwrap_or_default();
            lines.push((crate::field!(HEAD, "serial"), head.serial.to_string()));
            lines.push((crate::field!(HEAD, "header"), head.header.to_string()));
            lines.push((crate::field!(HEAD, "content"), head.content.to_string()));
            lines.push((crate::field!(HEAD, "signer"), signer));
            for record in &head.records {
                lines.push((crate::field!(HEAD, "record"), record.to_string()));
            }
        }
        let phase = if progress.phase.is_empty() {
            "applied"
        } else {
            progress.phase.as_str()
        };
        lines.push((crate::field!(HEAD, "phase"), phase.to_owned()));
        if let Some(why) = &progress.why {
            lines.push((crate::field!(HEAD, "why"), why.replace('\n', " ")));
        }
        if let Some(target) = &progress.target {
            lines.push((
                crate::field!(HEAD, "target-serial"),
                target.serial.to_string(),
            ));
            lines.push((
                crate::field!(HEAD, "target-header"),
                target.digest().to_string(),
            ));
            lines.push((
                crate::field!(HEAD, "target-content"),
                target.content.to_string(),
            ));
        }
        let spec = HEAD.write(&lines, "kernel");
        self.put(&Key::of(ENVELOPE, name), spec);
    }

    /// Whether break-glass recovery was opened this boot, as trust says.
    fn recovered(&self) -> bool {
        self.store
            .get(&Key::only("trust.Recovery.v1.state"))
            .is_some_and(|state| store::Read::of(&state.spec).get("used") == Some("true"))
    }

    /// Records apply `number`, which took, as `APPLIED` says, and lets go
    /// of all but the latest few.
    #[allow(clippy::too_many_arguments)]
    /// Decides apply `number`: its documents' verdicts, and whether they
    /// took. Only a successful request supplies a reservation.
    fn decide(
        &self,
        number: u64,
        text: &str,
        base: Option<&Base>,
        origin: Origin,
        intent: &mut Option<Reservation>,
        signer: &mut Option<String>,
    ) -> (bool, Vec<Verdict>) {
        let (application, restored) = match origin {
            Origin::Live(application) => (application, None),
            Origin::Restore(application, issuers) => (application, Some(issuers)),
        };
        let caller = application.caller();
        // Keep one routing decision for signature checks and dispatch.
        let parsed = parse(text);
        let route = parsed
            .as_ref()
            .ok()
            .map(|docs| self.route(docs, caller.on_behalf));
        let intent_only = matches!(
            route,
            Some(Ok(Submission::Request) | Err(Invalid::DeleteRequest))
        );
        if restored.is_some() && intent_only {
            return refused_origin("restoring settings cannot run a request");
        }
        // Acting for a document: only the intents its fields marked
        // `grants` name.
        if let Some(only) = &caller.only
            && let Some(other) = parsed
                .as_deref()
                .unwrap_or_default()
                .iter()
                .find(|d| !only.contains(&d.r#type()))
        {
            return (
                false,
                vec![Verdict {
                    document: other.id(),
                    rejection: Some(format!(
                        "acting for a document, it asks only for the intents that names, not {}",
                        other.r#type()
                    )),
                }],
            );
        }
        // A delegate acting for someone asks for intents alone.
        if caller.on_behalf && !intent_only {
            return (
                false,
                vec![Verdict {
                    document: String::new(),
                    rejection: Some(
                        "acting for someone, a program asks only for intents: config is applied by a person, signed"
                            .to_owned(),
                    ),
                }],
            );
        }
        if let Some(address) = &caller.memory
            && let Err(why) = proposal(&self.store, address, caller.permissions.as_deref())
        {
            return (
                false,
                vec![Verdict {
                    document: String::new(),
                    rejection: Some(why),
                }],
            );
        }
        // A proposal its proposer marked declined is no cause for config.
        // An intent may still name it, as the decline itself does.
        if !intent_only
            && let Some(address) = &caller.memory
            && declined(&self.store, address)
        {
            return (
                false,
                vec![Verdict {
                    document: String::new(),
                    rejection: Some(format!("based-on names a declined proposal: {address}")),
                }],
            );
        }
        // Who may not apply config is told so before anything is checked.
        if !intent_only
            && let Some(permissions) = &caller.permissions
            && !pki::may_apply_some(permissions)
        {
            return (
                false,
                vec![Verdict {
                    document: String::new(),
                    rejection: Some(format!(
                        "changing config needs w: this caller holds {}",
                        held_by(permissions)
                    )),
                }],
            );
        }
        // And w reaches each document's type: `w:network` network's kinds,
        // `w:inference.Model` models alone.
        if !intent_only
            && let Some(permissions) = &caller.permissions
            && let Ok(documents) = parsed.as_ref()
            && let Some(document) = documents.iter().find(|document| {
                !pki::may(permissions, 'w', &document.r#type(), pki::Class::Config)
            })
        {
            let r#type = document.r#type();
            store::audit::refused(&self.store, &caller.requester, &r#type, 'w', permissions);
            return (
                false,
                vec![Verdict {
                    document: document.id(),
                    rejection: Some(unpermitted(permissions, document, 'w')),
                }],
            );
        }
        // A reference in an expression is a read, by whoever applies it:
        // a document may read only what its applier may (`r` on the type),
        // so config's expansion, which reads anywhere, never shows them
        // more. One it can't read is, to it, a type the node doesn't have,
        // and refused as one. What's put back at boot was checked when it
        // was applied.
        if !intent_only
            && !caller.replays
            && let Ok(documents) = parsed.as_ref()
        {
            for document in documents {
                // A malformed document supplies no values. Report its
                // syntax error with the other verdicts in document order.
                let Ok(references) = crate::expression::document_references(document) else {
                    continue;
                };
                for reference in references {
                    let ty = &reference.r#type;
                    if crate::expression::readable(&self.store, ty, caller.permissions.as_deref()) {
                        continue;
                    }
                    if let Some(permissions) = &caller.permissions {
                        store::audit::refused(&self.store, &caller.requester, ty, 'r', permissions);
                    }
                    return (
                        false,
                        vec![Verdict {
                            document: document.id(),
                            rejection: Some(format!(
                                "{} reads {ty}, which this node doesn't have",
                                document.id()
                            )),
                        }],
                    );
                }
            }
        }
        // A parent is config the caller could read: no edit is based on a
        // read it wasn't let make (`pki::may_read_config`).
        if let Some(base) = base
            && !intent_only
            && let Some(granted) = &caller.permissions
            && !pki::may_read_config(granted, base.namespace.as_deref())
        {
            return (
                false,
                vec![Verdict {
                    document: String::new(),
                    rejection: Some(format!(
                        "this apply is based on {}, which its caller may not read",
                        base.namespace
                            .as_deref()
                            .map_or("all config".to_owned(), |ns| format!("{ns}'s config"))
                    )),
                }],
            );
        }
        // An edit of config is refused once its parent isn't the config in
        // force, judged after what the caller may apply, so the check tells
        // nobody anything they couldn't apply anyway;
        // an intent changes no config, so its parent doesn't matter,
        // and config's replay at boot puts back what passed this when it
        // was applied, its parent the config of then.
        if let Some(base) = base
            && !intent_only
            && !caller.replays
            && let Some(why) = self.moved(base)
        {
            let verdict = Verdict {
                document: String::new(),
                rejection: Some(why),
            };
            return (false, vec![verdict]);
        }
        // A signed apply names its parent, inside its signature, so it can't
        // be replayed onto a later config; but an apply only of permanent
        // kinds, which can only add, and config's replay at boot.
        if !intent_only
            && self.signing
            && caller.signed.is_some()
            && base.is_none()
            && !caller.replays
            && !parsed.as_ref().is_ok_and(|documents| {
                !documents.is_empty() && documents.iter().all(|d| self.permanent(&d.r#type()))
            })
        {
            return (
                false,
                vec![Verdict {
                    document: String::new(),
                    rejection: Some(
                        "a signed apply names its parent, the config it was made from: read the config, then sign and apply"
                            .to_owned(),
                    ),
                }],
            );
        }
        // Config is kept, to come back after a reboot: one that wouldn't fit
        // in the kept slot is refused before it commits, never lost after.
        if !intent_only
            && !caller.replays
            && let Some(why) = self.unkept(text, caller)
        {
            return (
                false,
                vec![Verdict {
                    document: String::new(),
                    rejection: Some(why),
                }],
            );
        }
        // Nothing takes a permanent kind's document away, or changes it.
        let held = documents(&self.store, None);
        if let Ok(documents) = parsed.as_ref()
            && let Some(document) = documents.iter().find(|d| {
                self.permanent(&d.r#type())
                    && (d.delete || held.iter().any(|h| h.id() == d.id() && h.spec != d.spec))
            })
        {
            return (
                false,
                vec![Verdict {
                    document: document.id(),
                    rejection: Some(format!(
                        "{} is permanent: once applied, it can't be taken back",
                        document.r#type()
                    )),
                }],
            );
        }
        // A record an envelope holds changes only through that envelope
        // (R6): the same spec changes nothing, another is refused, naming
        // it. A whole-namespace edit (`--replace`, `config revert`, the
        // console) deletes what it leaves out: an envelope's records it
        // leaves alone (decision 26), and refuses only an apply that would
        // do nothing else.
        if !intent_only
            && !caller.replays
            && let Ok(documents) = parsed.as_ref()
        {
            let enveloped = self.enveloped();
            let holder = |d: &Document| enveloped.get(&d.id()).cloned();
            let changed = documents.iter().find_map(|d| {
                let name = holder(d)?;
                let same = d.delete || held.iter().any(|h| h.id() == d.id() && h.spec == d.spec);
                (!same).then(|| (d.id(), name))
            });
            let only_deletions =
                !documents.is_empty() && documents.iter().all(|d| d.delete && holder(d).is_some());
            let refused = changed.or_else(|| {
                only_deletions.then(|| {
                    let d = &documents[0];
                    (d.id(), holder(d).unwrap_or_default())
                })
            });
            if let Some((id, name)) = refused {
                return (
                    false,
                    vec![Verdict {
                        document: id.clone(),
                        rejection: Some(format!(
                            "{id} is held by envelope {name}: it changes through a new serial of the envelope"
                        )),
                    }],
                );
            }
        }
        // A restore checked each kept apply's signature already.
        let issuer = if !intent_only && signer.is_none() {
            match self.signer(text, base, caller) {
                Ok((name, issuer)) => {
                    *signer = name;
                    issuer
                }
                Err(why) => {
                    return (
                        false,
                        vec![Verdict {
                            document: String::new(),
                            rejection: Some(why),
                        }],
                    );
                }
            }
        } else {
            Issuer::applier(caller)
        };
        // The merged configuration can have several authors. Retain each
        // document's own permissions while waiting for its named actions.
        // Nothing acquires the restorer's permissions by being replayed.
        if let Ok(documents) = parsed.as_ref() {
            let deadline = restored.as_ref().map(|_| Instant::now() + self.timeout);
            loop {
                let refusal = documents.iter().filter(|d| !d.delete).find_map(|document| {
                    match &restored {
                        None => issuer.refusal(self, document),
                        Some(authors) => match authors.get(&document.id()) {
                            Some(author) => author.refusal(self, document),
                            // A record already active when recovery began
                            // contributes no new grant.
                            None => self.grants_needs(document, None, "original applier"),
                        },
                    }
                });
                let Some(why) = refusal else { break };
                if deadline.is_some_and(|end| Instant::now() < end) {
                    thread::sleep(POLL);
                    continue;
                }
                return (
                    false,
                    vec![Verdict {
                        document: String::new(),
                        rejection: Some(why),
                    }],
                );
            }
        }
        // Restored settings already have history. A live change must
        // leave room for its whole record, including the original edit
        // even when only some of its documents reach the owners.
        let preview = restored.is_none().then_some(Preview {
            caller,
            signer: signer.as_deref(),
            base,
            body: text,
        });
        // An edit of one namespace that leaves nothing empties it; where
        // envelopes hold records there, it deletes the node's own and
        // leaves theirs (decision 26).
        if let Some(namespace) = base.and_then(|base| base.namespace.as_deref())
            && parsed.as_ref().is_ok_and(|documents| documents.is_empty())
        {
            let enveloped = self.enveloped();
            let own: Vec<Document> = documents(&self.store, Some(namespace))
                .into_iter()
                .filter(|d| !enveloped.contains_key(&d.id()))
                .collect();
            if own.len() == documents(&self.store, Some(namespace)).len() {
                return self.empty(number, namespace, preview);
            }
            let deletions: Vec<String> = own
                .iter()
                .filter_map(|d| Document::deletion(&d.id()).ok())
                .map(|d| d.to_string())
                .collect();
            if deletions.is_empty() {
                return (
                    false,
                    vec![Verdict {
                        document: namespace.to_owned(),
                        rejection: Some(format!(
                            "{namespace} holds only envelopes' records: they change through new serials"
                        )),
                    }],
                );
            }
            return self.run(number, &deletions.join("---\n"), preview);
        }
        // An intent is applied alone, and by whoever may ask for it.
        if let Ok(documents) = parsed.as_ref()
            && matches!(
                route,
                Some(Ok(Submission::Request) | Err(Invalid::Mixed | Invalid::DeleteRequest))
            )
        {
            return match (route,documents.as_slice()) {
                (Some(Err(Invalid::DeleteRequest)),[document]) => (
                    false,
                    vec![Verdict {
                        document: document.id(),
                        rejection: Some(
                            "an intent isn't deleted: it lasts until its owner is done, or its lifetime ends"
                                .to_owned(),
                        ),
                    }],
                ),
                (Some(Ok(Submission::Request)),[document]) => {
                    let (taken, verdicts, receipt) = self.ask(number, document, application, Some((text, base)));
                    *intent = receipt;
                    (taken, verdicts)
                }
                _ => (
                    false,
                    vec![Verdict {
                        document: String::new(),
                        rejection: Some("an intent is applied alone".to_owned()),
                    }],
                ),
            };
        }
        if let Some(permissions) = &caller.permissions
            && !pki::may_apply_some(permissions)
        {
            return (
                false,
                vec![Verdict {
                    document: String::new(),
                    rejection: Some(format!(
                        "changing config needs w: this caller holds {}",
                        held_by(permissions)
                    )),
                }],
            );
        }
        // A whole-namespace edit's deletions of envelopes' records are left
        // alone; anything else goes to the owners as it came.
        let enveloped = self.enveloped();
        if !caller.replays
            && let Ok(documents) = parse(text)
            && documents
                .iter()
                .any(|d| d.delete && enveloped.contains_key(&d.id()))
        {
            let kept: Vec<String> = documents
                .into_iter()
                .filter(|d| !(d.delete && enveloped.contains_key(&d.id())))
                .map(|d| d.to_string())
                .collect();
            return self.run(number, &kept.join("---\n"), preview);
        }
        self.run(number, text, preview)
    }

    /// Why `document` may not be admitted where its kind's published schema
    /// marks fields `grants: x` (`store::links::GRANTS`, read at any depth):
    /// each intent those fields name must be one the node offers, and
    /// `held` (none: all), its `whose`, must hold `x` on it, so a document
    /// never lets its program do what its signer couldn't.
    fn grants_needs(
        &self,
        document: &Document,
        held: Option<&[String]>,
        whose: &str,
    ) -> Option<String> {
        let Value::Map(values) = &document.spec else {
            return None;
        };
        let schema = self.store.get(&Key::new(
            &document.namespace,
            &format!("{}.schema", document.r#type()),
            ONLY,
        ))?;
        let (_, shape) = crate::yaml::parse(&String::from_utf8_lossy(&schema.spec))
            .ok()?
            .pop()?;
        store::request::granted(&shape, values)
            .find_map(|(field, intent)| {
                let namespace = store::names::namespace(&intent);
                let offered = matches!(
                    self.store.intent(&Collection::new(namespace, &intent)),
                    Some(Some(_))
                );
                if !offered {
                    return Some(format!(
                        "{}: its {field} names {intent}, which isn't an intent the node offers",
                        document.id()
                    ));
                }
                held.is_some_and(|held| !pki::may(held, 'x', &intent, pki::Class::Intent))
                    .then(|| {
                        format!(
                            "{}: its {field} names {intent}, which its {whose} may not run: that needs x on it",
                            document.id()
                        )
                    })
            })
    }

    /// Why `text`, applied by `caller`, wouldn't fit in the slot config
    /// keeps the applies in, as `config.Saved.v1.state` says how
    /// full it is (`kept-bytes`, `slot-bytes`); counted as kept whole, with
    /// room for its signature and certificate, since which older applies it
    /// replaces is config's to work out.
    fn unkept(&self, text: &str, caller: &Caller) -> Option<String> {
        let saved = self.store.get(&Key::only(crate::SAVED))?;
        let read = store::Read::of(&saved.spec);
        let field = |name: &str| -> Option<usize> { read.get(name)?.parse().ok() };
        let (kept, slot) = (field("kept-bytes")?, field("slot-bytes")?);
        let signed = caller
            .signed
            .as_ref()
            .map_or(0, |signed| signed.signature.len() * 2 + signed.signer.len());
        let after = kept + text.len() + signed + 256;
        (after > slot).then(|| {
            format!(
                "the kept config would no longer fit in its slot ({after} of {slot} bytes), so this wouldn't survive a reboot: apply fewer, whole-namespace edits, which replace the older applies"
            )
        })
    }

    /// Whether `type`'s owner marks it permanent (`permanent: yes` in its
    /// published schema): no apply takes its documents away.
    fn permanent(&self, r#type: &str) -> bool {
        let namespace = store::names::namespace(r#type);
        self.store
            .get(&Key::new(namespace, &format!("{type}.{SCHEMA}"), ONLY))
            .is_some_and(|schema| {
                String::from_utf8_lossy(&schema.spec)
                    .lines()
                    .any(|line| line == "permanent: yes")
            })
    }

    /// Whether `document` is an intent with a lifetime, asked for alone.
    fn is_intent(&self, document: &Document) -> bool {
        matches!(
            self.store
                .intent(&Collection::new(&document.namespace, &document.r#type())),
            Some(Some(_))
        )
    }

    fn route(&self, docs: &[Document], delegated: bool) -> Result<Submission, Invalid> {
        protocol::review::classify(
            docs.iter().map(|d| match (self.is_intent(d), d.delete) {
                (false, _) => Item::Setting,
                (true, false) => Item::Request,
                (true, true) => Item::DeleteRequest,
            }),
            delegated,
        )
    }

    /// Why the applied config for `base`'s scope is no longer `base`, if
    /// it isn't: it reads differently. The intake writes an apply before it
    /// takes the next, so none is ever half written.
    fn moved(&self, base: &Base) -> Option<String> {
        let scope = base.namespace.as_deref();
        let changed = "this apply was made against an older config: read it again and redo the edit, or re-sign it";
        // The config as a reader reads it, each sensitive value masked: the
        // parent a client could name, and nothing to test a guess against.
        let (settings, masks) = self.store.configuration_snapshot(scope);
        let read = masks.mask_all(&render(&settings));
        if store::parent(&read) != base.parent {
            return Some(changed.to_owned());
        }
        None
    }
}

/// What a caller hears of `document` when it can't see its type: what it
/// would hear if the node didn't have it. Its namespace stays, if it sees
/// anything there; otherwise the namespace isn't there either.
/// The facts the rules ask for, once [`Intake::signer`] has checked them:
/// trust refuses a revoked signer's signature, and the signer may sign
/// each document.
struct Checked;

impl envelope::Facts for Checked {
    fn permits(&self, _: &str, _: &str) -> bool {
        true
    }

    fn revoked(&self, _: &str) -> bool {
        false
    }
}

/// `documents`, the content `digest` names, as the rules see it: each
/// document's spec by its ID, and which are of a permanent kind.
fn content_of(
    digest: envelope::Digest,
    documents: &[Document],
    permanent: impl Fn(&Document) -> bool,
    intent: impl Fn(&Document) -> bool,
) -> envelope::Content {
    if let [document] = documents
        && intent(document)
    {
        return envelope::Content {
            digest,
            documents: BTreeMap::new(),
            permanent: BTreeSet::new(),
            intent: Some(document.r#type()),
        };
    }
    envelope::Content {
        digest,
        documents: documents.iter().map(|d| (d.id(), d.to_string())).collect(),
        permanent: documents
            .iter()
            .filter(|d| permanent(d))
            .map(Document::id)
            .collect(),
        intent: None,
    }
}

/// Every refusal among `verdicts`, as one line.
fn refusal(verdicts: &[Verdict]) -> String {
    verdicts
        .iter()
        .filter_map(|v| {
            v.rejection.as_deref().map(|why| match v.document.as_str() {
                "" => why.to_owned(),
                document => format!("{document}: {why}"),
            })
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Why `document` is refused to one whose `permissions` lack `letter` on
/// it. The letter is named only to one who can read about its type. To
/// anyone else, it isn't there.
fn unpermitted(permissions: &[String], document: &Document, letter: char) -> String {
    let r#type = document.r#type();
    let (doing, class, reach) = match letter {
        'x' => (
            "running",
            pki::Class::State,
            protocol::names::qualified_kind(&r#type),
        ),
        _ => ("changing", pki::Class::Config, document.namespace.as_str()),
    };
    if !pki::may(permissions, 'r', &r#type, class) {
        return unseen(permissions, document);
    }
    format!(
        "{doing} {type} needs {letter} on it, such as {letter}:{reach}: this caller holds {}",
        held_by(permissions)
    )
}

fn unseen(permissions: &[String], document: &Document) -> String {
    let namespace = &document.namespace;
    let sees_namespace =
        permissions
            .iter()
            .any(|permission| match pki::letters_and_reach(permission) {
                Ok((_, None)) => true,
                Ok((_, Some(reach))) => protocol::names::scope(reach) == namespace,
                Err(_) => false,
            });
    if sees_namespace {
        format!(
            "{namespace} has no kind {} version {}",
            document.kind, document.version
        )
    } else {
        format!("no plugin owns the namespace `{namespace}`")
    }
}

/// `spec` with each sensitive value given as the mask (`schema::MASK`)
/// taken from `in_force`, the document's spec now, at the same place; or
/// why not, when there's nothing there to keep.
fn keep_sensitive(
    spec: &Value,
    in_force: Option<&Value>,
    names: &BTreeSet<String>,
    path: &str,
) -> Result<Value, String> {
    match spec {
        Value::Map(entries) => entries
            .iter()
            .map(|(key, value)| {
                let at = format!("{path}.{key}");
                let before = in_force.and_then(|v| v.get(key));
                let value = match value {
                    Value::Scalar(text) if text == crate::schema::MASK && names.contains(key) => {
                        match before {
                            Some(kept @ Value::Scalar(_)) => kept.clone(),
                            _ => {
                                return Err(format!(
                                    "{at} is {MASK}, which keeps the value in force, and there's none: give its value",
                                    MASK = crate::schema::MASK
                                ));
                            }
                        }
                    }
                    other => keep_sensitive(other, before, names, &at)?,
                };
                Ok((key.clone(), value))
            })
            .collect::<Result<_, String>>()
            .map(Value::Map),
        Value::List(items) => items
            .iter()
            .enumerate()
            .map(|(n, item)| {
                let before = match in_force {
                    Some(Value::List(old)) => old.get(n),
                    _ => None,
                };
                keep_sensitive(item, before, names, &format!("{path}[{n}]"))
            })
            .collect::<Result<_, String>>()
            .map(Value::List),
        scalar => Ok(scalar.clone()),
    }
}

/// Render the same permanent intents that write_config replaces. A
/// request or an observation by that writer is never configuration.
pub fn documents(store: &Store, namespace: Option<&str>) -> Vec<Document> {
    from_settings(&store.configuration_snapshot(namespace).0)
}

fn render(records: &[store::Record]) -> String {
    from_settings(records)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("---\n")
}

fn from_settings(records: &[store::Record]) -> Vec<Document> {
    let mut documents: Vec<_> = records
        .iter()
        .filter_map(|record| {
            Document::from_record(record.key.namespace(), &record.key.r#type, &record.spec)
        })
        .collect();
    documents.sort_by_key(Document::id);
    documents
}

/// What a caller holds, for a refusal to say.
fn held_by(permissions: &[String]) -> String {
    if permissions.is_empty() {
        "nothing".to_owned()
    } else {
        permissions.join(", ")
    }
}

/// What an owner's verdict, `spec`, says: taken, or refused and why; none
/// before it says either.
fn said(spec: &str) -> Option<std::result::Result<(), String>> {
    let read = store::Read::of(spec.as_bytes());
    match read.get("verdict")? {
        "accept" => Some(Ok(())),
        _ => Some(Err(read
            .get("why")
            .unwrap_or("its owner refused it")
            .to_owned())),
    }
}

#[cfg(test)]
/// A verdict authorizes only its own namespace, even if one program
/// serves several. Collect every replacement before writing any of them.
/// The store rechecks the complete set and writes it under one lock.
fn write_config(
    store: &Store,
    touched: &BTreeSet<String>,
    documents: &[Document],
) -> Result<(), store::Error> {
    let mut types = Vec::new();
    for namespace in touched {
        let owner = Collection::new(
            namespace,
            &store.configuration().address(namespace, Role::Verdict),
        );
        types.extend(store.config_types(&owner)?);
    }
    let written = configuration::replacement(documents);
    store.write_intents(&types, &written)
}

#[cfg(test)]
mod commit {
    use super::*;

    fn claim(store: &Store, writer: Writer, ns: &str) -> Key {
        let key = Key::new(ns, &format!("{ns}.Value.v1"), "x");
        store
            .claim_described(
                writer,
                &[Collection::new(
                    ns,
                    &store.configuration().address(ns, Role::Verdict),
                )],
                "description: a verdict\n",
            )
            .unwrap();
        store.claim_intent(writer, &[key.collection()], None, "description: a setting\ntype: map\nfields:\n  - name: name\n    type: text\n    description: the setting\n  - name: value\n    type: text\n    description: its value\n").unwrap();
        key
    }

    fn settings(namespaces: &[&str], value: &str) -> Vec<Document> {
        let yaml = namespaces.iter().map(|ns| format!("api:\n  namespace: {ns}\n  kind: Value\n  version: v1\nspec:\n  name: x\n  value: {value}\n")).collect::<Vec<_>>().join("---\n");
        parse(&yaml).unwrap()
    }

    #[test]
    fn losing_one_owner_after_the_verdict_leaves_both_values_intact() {
        let store = Store::new();
        let second = store.writer();
        let a = claim(&store, store.writer(), "lab");
        let b = claim(&store, second, "lab.tools");
        let namespaces = BTreeSet::from(["lab".to_owned(), "lab.tools".to_owned()]);
        let both = |value| settings(&["lab", "lab.tools"], value);
        write_config(&store, &namespaces, &both("old")).unwrap();
        let before = [store.get(&a).unwrap(), store.get(&b).unwrap()];
        store.release(second);
        assert!(write_config(&store, &namespaces, &both("new")).is_err());
        assert_eq!([store.get(&a).unwrap(), store.get(&b).unwrap()], before);
    }

    #[test]
    fn sharing_a_writer_does_not_extend_an_apply_to_another_namespace() {
        let store = Store::new();
        let writer = store.writer();
        let a = claim(&store, writer, "lab");
        let b = claim(&store, writer, "lab.tools");
        let parent = BTreeSet::from(["lab".to_owned()]);
        let child = BTreeSet::from(["lab.tools".to_owned()]);
        write_config(&store, &child, &settings(&["lab.tools"], "kept")).unwrap();
        let original = store.get(&b).unwrap();
        write_config(&store, &parent, &settings(&["lab"], "new")).unwrap();
        assert_eq!(store.get(&b).as_ref(), Some(&original));
        assert!(store.get(&a).is_some());
        write_config(&store, &parent, &[]).unwrap();
        assert!(store.get(&a).is_none());
        assert_eq!(store.get(&b).as_ref(), Some(&original));
    }
}

#[cfg(test)]
mod linked {
    #[test]
    fn a_proposal_names_one_readable_persisted_record() {
        let store = store::Store::new();
        let writer = store.writer();
        let key = store::Key::of("lab.Report.v1.state", "abc123");
        store
            .claim_described(
                writer,
                &[key.collection()],
                "description: a report\nhistory: proposal\n",
            )
            .unwrap();
        let check =
            |address: &str, read: &str| super::proposal(&store, address, Some(&[read.to_owned()]));
        let short = "lab.Report.v1.state/abc123";
        assert_eq!(
            check(short, "r").unwrap_err(),
            "based-on needs a persistent proposal: lab.Report.v1.state/abc123"
        );
        store.persist(writer, &[key.collection()]).unwrap();
        assert_eq!(
            check(short, "r").unwrap_err(),
            "lab.Report.v1.state/abc123 isn't there"
        );
        store
            .create(writer, key.clone(), store::Written::default())
            .unwrap();
        check(short, "r:lab").unwrap();
        assert_eq!(key.to_string(), short);
        let other = store::Key::of("lab.Finding.v1.state", "abc123");
        store
            .claim_described(
                writer,
                &[other.collection()],
                "description: a finding\nhistory: entry\n",
            )
            .unwrap();
        store.persist(writer, &[other.collection()]).unwrap();
        store
            .create(writer, other, store::Written::default())
            .unwrap();
        assert_eq!(
            check("lab.Finding.v1.state/abc123", "r:lab").unwrap_err(),
            "based-on needs a persistent proposal: lab.Finding.v1.state/abc123"
        );
        assert_eq!(
            check(short, "r:other").unwrap_err(),
            "this caller may not read lab.Report.v1.state/abc123"
        );
        for bad in [
            "lab.Report.v1.state/*",
            "lab/lab.Report.v1.state/abc123",
            "lab.Report.v1.state/abc123#result",
            "lab/ready",
            "abc123",
        ] {
            assert_eq!(
                check(bad, "r").unwrap_err(),
                format!("based-on needs one record, <type>[/<id>]: {bad}")
            );
        }
    }
    /// The mark leads from the field to the record it names, and the store
    /// takes the claim with it.
    #[test]
    fn an_applys_based_on_leads_to_its_investigation() {
        store::described::fields(&super::APPLIED_RECORD.published(&[], &[])).unwrap();
        let published = format!(
            "class: state\n{}",
            super::APPLIED_RECORD.published(&[], &[])
        );
        let shape = store::described::shape(&published).unwrap();
        let read = store::Read::of(b"requester: admin\nbased-on: lab.Report.v1.state/abc123\n");
        let links: Vec<(String, String)> = store::links::links(&shape, &read.values)
            .into_iter()
            .map(|(field, address)| (field, address.to_string()))
            .collect();
        assert_eq!(
            links,
            [(
                "based-on".to_owned(),
                "lab.Report.v1.state/abc123".to_owned()
            )]
        );
    }
}
