// SPDX-License-Identifier: MPL-2.0

//! Compare actual store outcomes, including the bytes left after refusal.
use super::*;
use crate::configuration::{Change, Reference, Setting};
use protocol::request::Reply;
use std::{fmt::Write as _, time::Duration};

fn setting_for(key: &Key, fields: &str) -> Setting {
    let body = format!("name: {}\n{fields}", key.id);
    Setting {
        r#type: key.r#type.clone(),
        spec: yaml::parse(&body).unwrap().remove(0).1,
        references: Vec::new(),
    }
}

fn settings(mask: u32) -> usize {
    let store = Store::new();
    let judge = store.writer();
    let intake = store.writer();
    let ns = "garden.rooms";
    let proposals = store.configuration().address(ns, Role::Proposal);
    let verdicts = store.configuration().address(ns, Role::Verdict);
    let setting = Collection::new(ns, "garden.rooms.Vent.v1.configuration");
    let claim = || {
        store
            .claim_described(
                judge,
                &[Collection::new(ns, &verdicts)],
                "description: a verdict\n",
            )
            .unwrap();
        store
            .claim_intent(
                judge,
                std::slice::from_ref(&setting),
                None,
                "description: a setting\n",
            )
            .unwrap();
    };
    claim();
    store
        .claim_unmarked_described(
            intake,
            &[Collection::new(ns, &proposals)],
            "description: a proposal\n",
        )
        .unwrap();
    let ids = ["east", "west"];
    let docs = ids.map(|id| {
        (
            Key::new(ns, &setting.r#type, id),
            format!("name: {id}\nopen: true\n").into_bytes(),
        )
    });
    let committed = (|| -> Result<()> {
        let changes = docs
            .iter()
            .map(|(key, _)| setting_for(key, "open: true\n"))
            .collect();
        let mut review = store.review_configuration(1, Change::Settings(changes))?;
        let mut keys = review.proposals().to_vec();
        if mask & 16 != 0 {
            keys.push(keys[0].clone());
        }
        for k in &keys {
            review.propose(intake, k)?;
        }
        // Reuse the very same writer number. Comparing only its name
        // would allow both new answers to bless the old proposals.
        if mask & 4 != 0 {
            store.release(judge);
            claim();
        }
        for (i, key) in keys.iter().enumerate() {
            if i == 1 && mask & 8 != 0 {
                continue;
            }
            let vote = if mask & (1 << i) != 0 {
                "accept"
            } else {
                "reject"
            };
            store.create(
                judge,
                Key::new(ns, &verdicts, &key.id),
                format!("verdict: {vote}\n").into_bytes(),
            )?;
        }
        let _ = review.verdicts();
        review.commit()
    })()
    .is_ok();
    let installed = docs
        .iter()
        .filter(|(key, value)| store.get(key).is_some_and(|r| &r.spec == value))
        .count();
    assert_eq!(installed, if committed { 2 } else { 0 }, "mask {mask}");
    installed
}

fn inspection(mask: u32) -> (&'static str, bool) {
    let store = Store::new();
    let ns = "garden";
    let question = Key::new(ns, "garden.Vent.v1.check", "morning");
    let answer = Key::new(ns, "garden.Reading.v1.result", "morning");
    let writer = store.writer();
    let claim = || {
        store
            .claim_intent(
                writer,
                &[question.collection()],
                Some(Duration::from_secs(10)),
                &format!("description: a check\nresult: {}\n", answer.r#type),
            )
            .unwrap();
        store
            .claim_described(writer, &[answer.collection()], "description: an answer\ntype: map\nfields:\n  - name: phase\n    type: text\n    description: what the inspector reported\n")
            .unwrap();
    };
    claim();
    store
        .ask(question.clone(), b"room: east\n".to_vec())
        .unwrap();
    let put = |phase: &str| {
        let body = format!("phase: {phase}\n").into_bytes();
        match store.get(&answer) {
            Some(r) => store.update(writer, &answer, r.version, body).unwrap(),
            None => store.create(writer, answer.clone(), body).unwrap(),
        };
    };
    if let Some(phase) =
        [None, Some("running"), Some("done"), Some("failed")][((mask >> 5) & 3) as usize]
    {
        put(phase);
    }
    if mask & 1024 != 0 {
        put("inspecting");
    }
    if mask & 512 != 0 {
        put("running");
    }
    if mask & 128 != 0 {
        store.release(writer);
        claim();
        put("running");
    }
    let state = store.state();
    let deadline = state.asked[&question].until;
    let now = if mask & 256 != 0 {
        deadline
    } else {
        deadline - Duration::from_secs(1)
    };
    let label = match state.response_at(&question, now) {
        Err(_) => "unavailable",
        Ok(None) => "waiting",
        Ok(Some((Reply::Running, _))) => "running",
        Ok(Some((Reply::Acknowledged, _))) => "acknowledged",
        Ok(Some((Reply::Done, _))) => "done",
        Ok(Some((Reply::Failed, _))) => "failed",
    };
    (
        label,
        state.delegated_at(&question, now, |_| true).is_some(),
    )
}

#[test]
fn intake_cases() {
    let mut rows = String::from("mask\tinstalled\tanswer\tdelegates\n");
    // Exercise five configuration and six independent request inputs, then all pairs.
    let batches: Vec<_> = (0..32).map(settings).collect();
    let reports: Vec<_> = (0..64).map(|n| inspection(n << 5)).collect();
    for mask in 0..2048 {
        let installed = batches[mask & 31];
        let (answer, delegates) = reports[mask >> 5];
        assert_eq!(installed, if mask & 31 == 3 { 2 } else { 0 });
        assert_eq!(delegates, answer == "running");
        writeln!(rows, "{mask}\t{installed}\t{answer}\t{delegates}").unwrap();
    }
    if let Ok(path) = std::env::var("INTAKE_OUT") {
        std::fs::write(path, rows).unwrap();
    }
}
#[test]
fn even_an_acceptance_cannot_cover_a_changed_proposal_or_a_newer_setting() {
    for edit_proposal in [true, false] {
        let store = Store::new();
        let judge = store.writer();
        let intake = store.writer();
        let ns = "garden";
        let setting = Key::new(ns, "garden.Light.v1.configuration", "east");
        let proposal = Key::new(
            ns,
            &store.configuration().address(ns, Role::Proposal),
            "1.0.1",
        );
        let verdict = Key::new(
            ns,
            &store.configuration().address(ns, Role::Verdict),
            "1.0.1",
        );
        store
            .claim_described(judge, &[verdict.collection()], "description: a verdict\n")
            .unwrap();
        store
            .claim_intent(
                judge,
                &[setting.collection()],
                None,
                "description: a light\n",
            )
            .unwrap();
        store
            .claim_unmarked_described(
                intake,
                &[proposal.collection()],
                "description: a proposal\n",
            )
            .unwrap();
        let seed = |level| {
            store
                .write_intents(
                    &[setting.collection()],
                    &[(setting.clone(), format!("level: {level}\n").into_bytes())],
                )
                .unwrap()
        };
        seed(1);
        let mut review = store
            .review_configuration(
                1,
                Change::Settings(vec![setting_for(&setting, "level: 2\n")]),
            )
            .unwrap();
        review.propose(intake, &proposal).unwrap();
        store
            .create(judge, verdict, b"verdict: accept\n".to_vec())
            .unwrap();
        assert!(review.verdicts()[0].is_some());
        if edit_proposal {
            let revision = store.get(&proposal).unwrap().version;
            store
                .update(intake, &proposal, revision, b"level: 3\n".to_vec())
                .unwrap();
        } else {
            seed(4);
        }
        assert!(review.commit().is_err());
        assert_eq!(
            store.get(&setting).unwrap().spec,
            if edit_proposal {
                b"level: 1\n"
            } else {
                b"level: 4\n"
            }
        );
    }
}

// Exercise the state service's real proposal and verdict records. Compare
// the private decision history separately from the reader's notices.
#[test]
fn live_cases() {
    let mut rows = String::from("mask\tfirst\tsecond\teast\twest\tdecisions\tnotices\n");
    for mask in 0..256u32 {
        let store = Store::new();
        let owner = store.writer();
        let intake = store.writer();
        let ns = "garden";
        let setting = Collection::new(ns, "garden.Vent.v1.configuration");
        let proposal = store.configuration().address(ns, Role::Proposal);
        let verdict = store.configuration().address(ns, Role::Verdict);
        store
            .claim_described(
                owner,
                &[Collection::new(ns, &verdict)],
                "description: a verdict\n",
            )
            .unwrap();
        store
            .claim_intent(
                owner,
                std::slice::from_ref(&setting),
                None,
                "description: a setting\n",
            )
            .unwrap();
        store
            .claim_unmarked_described(
                intake,
                &[Collection::new(ns, &proposal)],
                "description: a proposal\n",
            )
            .unwrap();
        let vents = ["east", "west"].map(|id| Key::new(ns, &setting.r#type, id));
        let watch = store.watch(&setting);
        assert!(matches!(watch.recv().unwrap(), crate::Event::Snapshot(_)));
        let mut notices = 0;
        let [first, second] = [0, 1].map(|round| {
            let bits = (mask >> (4 * round)) & 15;
            let mut docs = Vec::new();
            let mut votes = Vec::new();
            for (index, key) in vents.iter().enumerate() {
                let target = if bits & 4 != 0 { &vents[0] } else { key };
                docs.push(setting_for(target, &format!("level: {}\n", round + 1)));
                votes.push(bits & (1 << index) != 0);
            }
            if bits & 8 != 0 {
                docs.reverse();
                votes.reverse();
            }
            let mut review = store
                .review_configuration(round as u64, Change::Settings(docs))
                .unwrap();
            for (key, permitted) in review.proposals().to_vec().iter().zip(votes) {
                review.propose(intake, key).unwrap();
                let answer = Key::new(ns, &verdict, &key.id);
                let vote = if permitted { "accept" } else { "reject" };
                store
                    .create(owner, answer, format!("verdict: {vote}\n").into_bytes())
                    .unwrap();
            }
            assert!(review.verdicts().iter().all(Option::is_some));
            let applied = review.commit().is_ok();
            let count = watch.try_iter().count();
            assert_eq!(count, if applied { 2 } else { 0 }, "mask {mask}");
            notices += count;
            applied
        });
        let [east, west] = vents.each_ref().map(|key| {
            store.get(key).map_or(0, |record| {
                Read::of(&record.spec)
                    .get("level")
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
            })
        });
        let receipts: Vec<_> = store
            .decisions()
            .into_iter()
            .filter(|d| d.cause == "configuration")
            .collect();
        assert_eq!(receipts.len(), 4);
        let mut decisions = 0;
        for (pair, accepted) in receipts.chunks_exact(2).zip([first, second]) {
            assert_eq!(pair[0].sequence, pair[0].transaction);
            assert_eq!(pair[0].sequence + 1, pair[1].sequence);
            assert_eq!(pair[0].transaction, pair[1].transaction);
            for receipt in pair {
                assert_eq!(
                    receipt.outcome,
                    if accepted { "accepted" } else { "refused" }
                );
                if !accepted {
                    assert_eq!(receipt.before, receipt.after);
                }
            }
            decisions += 1;
        }
        writeln!(
            rows,
            "{mask}\t{first}\t{second}\t{east}\t{west}\t{decisions}\t{notices}"
        )
        .unwrap();
    }
    assert_eq!(rows.lines().count(), 257);
    if let Some(output) = std::env::var_os("LIVE_OUT") {
        std::fs::write(output, rows).unwrap();
    }
}

// Both reviews have every approval against the same empty starting point.
// Whichever takes the lock second must see the new settings and stop.
#[test]
fn two_approved_reviews_cannot_commit_the_same_starting_point() {
    use std::sync::Barrier;
    let store = Store::new();
    let owner = store.writer();
    let intake = store.writer();
    let ns = "garden";
    let kind = Collection::new(ns, "garden.Vent.v1.configuration");
    let proposal = store.configuration().address(ns, Role::Proposal);
    let verdict = store.configuration().address(ns, Role::Verdict);
    store
        .claim_described(
            owner,
            &[Collection::new(ns, &verdict)],
            "description: a verdict\n",
        )
        .unwrap();
    store
        .claim_intent(
            owner,
            std::slice::from_ref(&kind),
            None,
            "description: a setting\n",
        )
        .unwrap();
    store
        .claim_unmarked_described(
            intake,
            &[Collection::new(ns, &proposal)],
            "description: a proposal\n",
        )
        .unwrap();
    let keys = ["east", "west"].map(|id| Key::new(ns, &kind.r#type, id));
    let prepare = |level: u64| {
        let docs = keys
            .iter()
            .map(|k| setting_for(k, &format!("level: {level}\n")))
            .collect();
        let mut review = store
            .review_configuration(level, Change::Settings(docs))
            .unwrap();
        for key in review.proposals().to_vec() {
            review.propose(intake, &key).unwrap();
            store
                .create(
                    owner,
                    Key::new(ns, &verdict, &key.id),
                    b"verdict: accept\n".to_vec(),
                )
                .unwrap();
        }
        assert!(review.verdicts().iter().all(Option::is_some));
        review
    };
    let reviews = [prepare(1), prepare(2)];
    let start = Barrier::new(2);
    let watch = store.watch(&kind);
    assert!(matches!(watch.recv().unwrap(), crate::Event::Snapshot(_)));
    let accepted = std::thread::scope(|scope| {
        let gate = &start;
        reviews
            .map(|review| {
                scope.spawn(move || {
                    gate.wait();
                    review.commit().is_ok()
                })
            })
            .map(|job| job.join().unwrap())
    });
    assert_ne!(accepted[0], accepted[1]);
    let level = if accepted[0] { 1 } else { 2 };
    let visible = watch.try_iter().collect::<Vec<_>>();
    assert_eq!(visible.len(), 2);
    for key in keys {
        let row = store.get(&key).unwrap();
        assert_eq!(
            row.spec,
            format!("name: {}\nlevel: {level}\n", key.id).as_bytes()
        );
        assert!(visible.contains(&crate::Event::Created(row)));
    }
    let audit: Vec<_> = store
        .decisions()
        .into_iter()
        .filter(|d| d.cause == "configuration")
        .collect();
    assert_eq!(audit.len(), 4);
    assert_eq!(audit[0].transaction, audit[1].transaction);
    assert_eq!(audit[2].transaction, audit[3].transaction);
    assert!(audit[1].sequence < audit[2].sequence);
    assert!(audit[2..].iter().all(|d| d.outcome == "refused"));
    for receipt in &audit[..2] {
        assert_eq!(receipt.outcome, "accepted");
        assert_eq!(receipt.basis.len(), 4);
        for (key, revision) in receipt.basis.iter() {
            assert!([format!("{level}.0.2"), format!("{level}.1.2")].contains(&key.id));
            assert_eq!(store.get(key).unwrap().version, *revision);
        }
    }
}

// Two vents share one owner. A count of approvals in this namespace
// cannot tell us which fields each approval was meant to authorize.
struct Greenhouse {
    store: Store,
    owner: Writer,
    intake: Writer,
    vents: [Key; 2],
}

impl Greenhouse {
    fn new() -> Self {
        let store = Store::new();
        let owner = store.writer();
        let intake = store.writer();
        let ns = "garden.rooms";
        let vents =
            ["east", "west"].map(|id| Key::new(ns, "garden.rooms.Vent.v1.configuration", id));
        let binding = |role| Collection::new(ns, &store.configuration().address(ns, role));
        store
            .claim_described(owner, &[binding(Role::Verdict)], "description: a verdict\n")
            .unwrap();
        store
            .claim_intent(
                owner,
                &[vents[0].collection()],
                None,
                "description: a vent\n",
            )
            .unwrap();
        store
            .claim_unmarked_described(
                intake,
                &[binding(Role::Proposal)],
                "description: a proposal\n",
            )
            .unwrap();
        let garden = Self {
            store,
            owner,
            intake,
            vents,
        };
        garden.seed(1);
        garden
    }

    fn seed(&self, east: u32) {
        let rows = [
            (
                self.vents[0].clone(),
                format!("name: east\nlevel: {east}\n").into_bytes(),
            ),
            (self.vents[1].clone(), b"name: west\nlevel: 2\n".to_vec()),
        ];
        self.store
            .write_intents(&[self.vents[0].collection()], &rows)
            .unwrap();
    }

    fn vote(&self, key: &Key, accept: bool) {
        let answer = self.store.answer_to(key);
        let vote = if accept { "accept" } else { "reject" };
        let body = format!("verdict: {vote}\n").into_bytes();
        if let Some(record) = self.store.get(&answer) {
            self.store
                .update(self.owner, &answer, record.version, body)
                .unwrap();
        } else {
            self.store.create(self.owner, answer, body).unwrap();
        }
    }
}

#[test]
fn review_cases() {
    let mut rows = String::from("case\tinstalled\n");
    for case in 0..64u32 {
        let garden = Greenhouse::new();
        let store = &garden.store;
        let fields = ["level: 10\n", "level: 20\n"];
        let order = if case & 4 == 0 { [0, 1] } else { [1, 0] };
        let settings = order.map(|i| setting_for(&garden.vents[i], fields[i]));
        let mut review = store
            .review_configuration(42, Change::Settings(settings.into()))
            .unwrap();
        let keys = review.proposals().to_vec();
        assert_eq!(keys.len(), 2);
        let mut questions = Vec::new();
        for (position, i) in order.into_iter().enumerate() {
            let key = &keys[position];
            assert_eq!(key.id, format!("42.{position}.2"));
            review.propose(garden.intake, key).unwrap();
            let question = store.get(key).unwrap();
            let text = std::str::from_utf8(&question.spec).unwrap();
            let parsed = yaml::parse(text).unwrap();
            assert_eq!(parsed.len(), 1);
            let document = &parsed[0].1;
            assert_eq!(
                document.get("api"),
                Some(&crate::configuration::record_api(&garden.vents[i].r#type))
            );
            assert_eq!(
                document.get("spec"),
                Some(&setting_for(&garden.vents[i], fields[i]).spec)
            );
            questions.push(question);
            garden.vote(key, case & (1 << i) != 0);
        }
        assert!(review.verdicts().iter().all(Option::is_some));

        // Intervene after both replies. Even two positive votes must fail
        // if questions trade places or the starting state or a vote changes.
        if case & 8 != 0 {
            for i in 0..2 {
                store
                    .update(
                        garden.intake,
                        &keys[i],
                        questions[i].version,
                        questions[1 - i].spec.clone(),
                    )
                    .unwrap();
            }
        }
        if case & 16 != 0 {
            garden.seed(3);
        }
        if case & 32 != 0 {
            garden.vote(&keys[0], false);
        }
        let installed = review.commit().is_ok();
        assert_eq!(installed, case & 59 == 3, "case {case}");
        let expected = if installed {
            [10, 20]
        } else if case & 16 != 0 {
            [3, 2]
        } else {
            [1, 2]
        };
        for (vent, level) in garden.vents.iter().zip(expected) {
            let record = store.get(vent).unwrap();
            assert_eq!(
                record.spec,
                format!("name: {}\nlevel: {level}\n", vent.id).as_bytes(),
                "case {case}"
            );
        }
        writeln!(rows, "{case}\t{installed}").unwrap();
    }
    if let Some(path) = std::env::var_os("REVIEW_OUT") {
        std::fs::write(path, rows).unwrap();
    }
}

#[test]
fn clearing_requires_a_distinct_question_and_the_exact_observed_answer() {
    for (accept, replace) in [(false, false), (true, false), (true, true)] {
        let garden = Greenhouse::new();
        let store = &garden.store;
        assert!(
            store
                .review_configuration(5, Change::Settings(Vec::new()))
                .is_err()
        );
        let mut review = store
            .review_configuration(5, Change::Clear("garden.rooms".into()))
            .unwrap();
        assert_eq!(review.proposals().len(), 1);
        let key = review.proposals()[0].clone();
        assert_eq!(key.id, "5.0.1");
        review.propose(garden.intake, &key).unwrap();
        assert_eq!(store.get(&key).unwrap().spec, b"emptied: garden.rooms\n");
        garden.vote(&key, accept);
        assert!(review.verdicts()[0].is_some());
        if replace {
            // The opinion changes and returns to the same text. Its first
            // revision can no longer be cited as the basis for this change.
            garden.vote(&key, false);
            garden.vote(&key, true);
            assert!(review.verdicts()[0].is_some());
        }
        let cleared = review.commit().is_ok();
        assert_eq!(cleared, accept && !replace);
        for vent in &garden.vents {
            assert_eq!(store.get(vent).is_none(), cleared);
        }
    }
}

#[test]
fn a_question_and_its_answer_must_be_unambiguous() {
    assert!(accepts(b"verdict: accept\n"));
    for message in [
        "verdict: accept\nverdict: reject\n",
        "verdict:\n  - accept\n  - reject\n",
        "verdict: reject\n---\nverdict: accept\n",
    ] {
        assert!(!accepts(message.as_bytes()), "{message}");
    }
    let garden = Greenhouse::new();
    let mut change = setting_for(&garden.vents[0], "level: 5\n");
    if let yaml::Value::Map(fields) = &mut change.spec {
        fields.push(("name".into(), yaml::Value::Scalar("west".into())));
    }
    assert!(
        garden
            .store
            .review_configuration(1, Change::Settings(vec![change]))
            .is_err()
    );
}

#[test]
fn reference_values_help_the_owner_judge_but_never_replace_the_expression() {
    let garden = Greenhouse::new();
    let store = &garden.store;
    let mut east = setting_for(
        &garden.vents[0],
        "level: ${garden.Light.v1.state/sky.level}\n",
    );
    east.references.push(Reference {
        r#type: "garden.Light.v1.state".into(),
        id: "sky".into(),
        field: "level".into(),
        value: "10".into(),
    });
    let original = yaml::render(&east.spec);
    let mut review = store
        .review_configuration(7, Change::Settings(vec![east]))
        .unwrap();
    let proposal = review.proposals()[0].clone();
    review.propose(garden.intake, &proposal).unwrap();
    let question = store.get(&proposal).unwrap();
    let parsed = yaml::parse(std::str::from_utf8(&question.spec).unwrap()).unwrap();
    assert_eq!(parsed.len(), 2);
    assert_eq!(yaml::render(parsed[0].1.get("spec").unwrap()), original);
    let Some(yaml::Value::List(inputs)) = parsed[1].1.get("references") else {
        panic!("the owner needs the expression inputs");
    };
    assert_eq!(inputs.len(), 1);
    assert_eq!(
        inputs[0].get("value").and_then(yaml::Value::as_str),
        Some("10")
    );
    garden.vote(&proposal, true);
    assert!(review.verdicts()[0].is_some());
    review.commit().unwrap();
    assert_eq!(
        store.get(&garden.vents[0]).unwrap().spec,
        original.as_bytes()
    );
}
