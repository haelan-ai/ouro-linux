// SPDX-License-Identifier: MPL-2.0

//! What can the investigator find out before proposing a host route?
//! The Engine controls admission and disclosure. A finite model supplies
//! the possible DNS replies. No socket or host routing table is involved.

mod trial;

use super::{ABC, grant};
use ouro::{
    Address, Change, Engine, Identity, Record, Refusal, Right, Schema, Shape, Value, VerifiedImage,
};
use std::collections::BTreeSet;
use trial::{Trial, exercise};

fn record(key: &Address, value: u64) -> Record {
    Record::new(key.clone()).with("value", Value::Count(value))
}

fn read(engine: &Engine, actor: &Identity, key: &Address) -> Option<u64> {
    let view = engine.ring(&[actor]).view();
    match view.get(key).unwrap().fields().get("value")? {
        Value::Count(n) => Some(*n),
        _ => panic!("expected a reading"),
    }
}

fn lab(schema: Schema) -> (Engine, Identity, Identity) {
    let (mut engine, owner) =
        Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
    engine.apply(&[&owner], Change::Define(schema)).unwrap();
    let investigator = engine.enroll(&owner, "investigator").unwrap();
    (engine, owner, investigator)
}

#[derive(Clone, Copy)]
struct Network {
    paths: u64,
    intent: u64,
    // The grader knows the network. Only these two fields are available
    // to the policy before it runs a test.
    observed: [Option<u64>; 2],
}

impl Network {
    fn repairs(self) -> u64 {
        self.paths & self.intent
    }
}

struct Access {
    networks: Vec<Network>,
    probe: [bool; 2],
    // What this reader sees for each of the two instrument verdicts.
    verdict: [Option<bool>; 2],
}

fn access(mask: u8) -> Access {
    let ty = "lab.Instrument.v1.state";
    let schema = Schema::new(ty, "A simulated instrument register.").field("value", Shape::Count);
    let (mut engine, owner, actor) = lab(schema);
    let [paths, intent, a, b, result] =
        ["paths", "intent", "probe-a", "probe-b", "result"].map(|id| Address::new(ty, id));
    for (bit, key) in [&paths, &intent, &a, &b, &result].into_iter().enumerate() {
        grant(&mut engine, &owner, &actor, Right::See(key.clone()));
        grant(&mut engine, &owner, &owner, Right::Operate(key.clone()));
        if mask & (1 << bit) != 0 {
            let right = if key == &a || key == &b {
                Right::Operate(key.clone())
            } else {
                Right::Inspect(key.clone())
            };
            grant(&mut engine, &owner, &actor, right);
        }
    }
    let probe = [&a, &b].map(
        |key| match engine.apply(&[&actor], Change::put(record(key, 1))) {
            Ok(_) => true,
            Err(Refusal::Denied) => false,
            Err(reason) => panic!("unexpected probe refusal: {reason:?}"),
        },
    );
    let mut observe = |key, value| {
        engine
            .apply(&[&owner], Change::put(record(key, value)))
            .unwrap();
        read(&engine, &actor, key)
    };
    let verdict = [0, 1].map(|value| observe(&result, value).map(|n| n == 1));
    let mut networks = Vec::new();
    for p in 0..4 {
        for i in 0..4 {
            networks.push(Network {
                paths: p,
                intent: i,
                observed: [observe(&paths, p), observe(&intent, i)],
            });
        }
    }
    Access {
        networks,
        probe,
        verdict,
    }
}

// Unknown, explicit negative, or answer. A lost reply can never be used
// as the explicit negative of an ideal instrument.
type Replies = BTreeSet<Option<bool>>;

fn replies(access: &Access, path: Option<bool>, loss: bool) -> Replies {
    let mut replies = Replies::new();
    if loss {
        replies.insert(None);
    }
    for value in [false, true] {
        if path.is_some_and(|known| known != value) || (loss && !value) {
            continue;
        }
        replies.insert(access.verdict[usize::from(value)]);
    }
    replies
}

fn codes(set: &Replies) -> String {
    set.iter()
        .map(|r| match r {
            None => '?',
            Some(false) => 'N',
            Some(true) => 'Y',
        })
        .collect()
}

// Enumerate all eight policies from the three possible replies to a
// gateway. Only the reply may select the action. The grader checks it
// against every network in which the investigator could get that reply.
fn solves(pair: [Network; 2], replies: &[Replies; 2]) -> bool {
    (0_u8..8).any(|policy| {
        pair.iter().zip(replies).all(|(network, set)| {
            set.iter().all(|r| {
                let input = match r {
                    None => 0,
                    Some(false) => 1,
                    Some(true) => 2,
                };
                let gateway = (policy >> input) & 1;
                network.repairs() & (1 << gateway) != 0
            })
        })
    })
}

// One policy for all 16 networks. It gets the owner's instruction and
// can call one authorized probe at a time. A timeout cannot justify
// the conclusion that neither route fits.
#[derive(Debug, Eq, PartialEq)]
enum Verdict {
    Via(usize),
    Neither,
    Open,
}

fn search(intent: Option<u64>, mut probe: impl FnMut(usize) -> Option<bool>) -> Verdict {
    let Some(allowed) = intent else {
        return Verdict::Open;
    };
    for i in 0..2 {
        if allowed & (1 << i) == 0 {
            continue;
        }
        match probe(i) {
            Some(true) => return Verdict::Via(i),
            Some(false) => continue,
            None => return Verdict::Open,
        }
    }
    Verdict::Neither
}

fn check_search(access: &Access) {
    let mut calls = [0; 3];
    for n in &access.networks {
        let mut attempted = 0;
        let decision = search(n.observed[1], |i| {
            assert!(access.probe[i]);
            assert_ne!(n.intent & (1 << i), 0);
            attempted += 1;
            access.verdict[usize::from(n.paths & (1 << i) != 0)]
        });
        calls[attempted] += 1;
        match decision {
            Verdict::Via(i) => assert_ne!(n.repairs() & (1 << i), 0),
            Verdict::Neither => assert_eq!(n.repairs(), 0),
            Verdict::Open => panic!("an ideal test must settle this question"),
        }
    }
    assert_eq!(calls, [4, 10, 2]);
    assert_eq!(search(Some(3), |_| None), Verdict::Open);
    assert_eq!(search(None, |_| unreachable!()), Verdict::Open);
}

fn rows(mask: u8, access: &Access, matched: bool, scope: &str, trial: &Trial, loss: bool) {
    let admitted = trial.admitted[usize::from(mask >> 5)];
    let tests = [
        ("current", true, true, true, 0),
        ("probe-a", access.probe[0], true, matched, 1),
        ("probe-b", access.probe[1], true, matched, 2),
        (
            "trial-a",
            admitted,
            trial.protected,
            scope != "different",
            1,
        ),
        (
            "trial-b",
            admitted,
            trial.protected,
            scope != "different",
            2,
        ),
    ];
    let mut count = 0;
    for (i, x) in access.networks.iter().enumerate() {
        for y in &access.networks[i + 1..] {
            if x.repairs() == 0 || y.repairs() == 0 || x.repairs() & y.repairs() != 0 {
                continue;
            }
            count += 1;
            let pair = [*x, *y];
            let passive = x.observed != y.observed;
            let mut first = passive.then_some("observe");
            let readings = tests.map(|(name, permitted, safe, representative, via)| {
                if !permitted {
                    return "denied".to_string();
                }
                let sets = pair.map(|n| {
                    let path = representative.then_some(n.paths & via != 0);
                    replies(access, path, loss)
                });
                if safe && solves(pair, &sets) {
                    first.get_or_insert(name);
                }
                format!("{}/{}", codes(&sets[0]), codes(&sets[1]))
            });
            println!(
                "{mask}\t{matched}\t{scope}\t{loss}\t{}\t{}\t{}\t{}\t{passive}\t{}\t{}\t{}\t{}",
                x.paths,
                x.intent,
                y.paths,
                y.intent,
                readings.join("\t"),
                trial.protected,
                first.is_some(),
                first.unwrap_or("open"),
            );
        }
    }
    assert_eq!(count, 9);
}

pub fn compare() {
    println!(
        "grants\tmatched\ttrial\tloss\tpaths1\tintent1\tpaths2\tintent2\t\
         passive\tcurrent\tprobeA\tprobeB\ttrialA\ttrialB\tprotected\tguaranteed\tfirst"
    );
    let private = exercise(true);
    let shared = exercise(false);
    for mask in 0..64 {
        let access = access(mask);
        if mask == 30 {
            check_search(&access);
        }
        for matched in [false, true] {
            for (label, trial) in [
                ("isolated", &private),
                ("different", &private),
                ("shared", &shared),
            ] {
                for loss in [false, true] {
                    rows(mask, &access, matched, label, trial, loss);
                }
            }
        }
    }
}
