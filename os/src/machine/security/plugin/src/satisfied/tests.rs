// SPDX-License-Identifier: MPL-2.0

use std::collections::{BTreeMap, BTreeSet};

use super::{Program, Reason, Unsatisfied, satisfied};

fn program(name: &str, produces: &[&str], wants: &[&str], waits: &[&str]) -> Program {
    let owned = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();
    Program {
        name: name.to_owned(),
        produces: owned(produces),
        wants: owned(wants),
        waits: owned(waits),
    }
}

/// A set where every want has its one producer, and waits run one way,
/// is satisfied.
#[test]
fn a_set_that_has_what_it_wants_is_satisfied() {
    let programs = [
        program("a", &["a.State.v1.state", "a/up"], &[], &[]),
        program("b", &["b.State.v1.state"], &["a.State.v1.state"], &["a/up"]),
        program("c", &[], &["a.State.v1.state", "b.State.v1.state"], &[]),
    ];
    assert_eq!(satisfied(&programs), []);
}

/// A want nobody produces names the program and the want; a wait is a
/// want too.
#[test]
fn a_want_nobody_produces_is_unproduced() {
    let programs = [program(
        "a",
        &["a.State.v1.state"],
        &["b.State.v1.state"],
        &["c/up"],
    )];
    assert_eq!(
        satisfied(&programs),
        [
            Unsatisfied {
                program: "a".into(),
                want: "b.State.v1.state".into(),
                reason: Reason::Unproduced,
            },
            Unsatisfied {
                program: "a".into(),
                want: "c/up".into(),
                reason: Reason::Unproduced,
            },
        ]
    );
}

/// What two programs produce is named for each of them.
#[test]
fn a_name_produced_twice_names_both() {
    let programs = [
        program("a", &["x.State.v1.state"], &[], &[]),
        program("b", &["x.State.v1.state"], &[], &[]),
    ];
    let both = Reason::ProducedTwice(vec!["a".into(), "b".into()]);
    assert_eq!(
        satisfied(&programs),
        [
            Unsatisfied {
                program: "a".into(),
                want: "x.State.v1.state".into(),
                reason: both.clone(),
            },
            Unsatisfied {
                program: "b".into(),
                want: "x.State.v1.state".into(),
                reason: both,
            },
        ]
    );
}

/// Programs that wait on each other, through any number of others, are a
/// loop; reading each other's state without waiting isn't, and waiting on
/// what it produces itself isn't either.
#[test]
fn programs_that_wait_on_each_other_are_a_loop() {
    let programs = [
        program("a", &["a/up"], &[], &["c/up"]),
        program("b", &["b/up"], &[], &["a/up"]),
        program("c", &["c/up"], &[], &["b/up"]),
        program("d", &["d/up"], &["a/up"], &["d/up"]),
    ];
    let three = Reason::Loop(vec!["a".into(), "b".into(), "c".into()]);
    assert_eq!(
        satisfied(&programs),
        [
            Unsatisfied {
                program: "a".into(),
                want: "c/up".into(),
                reason: three.clone(),
            },
            Unsatisfied {
                program: "b".into(),
                want: "a/up".into(),
                reason: three.clone(),
            },
            Unsatisfied {
                program: "c".into(),
                want: "b/up".into(),
                reason: three,
            },
        ]
    );
    let reading = [
        program("a", &["a/up"], &["b/up"], &[]),
        program("b", &["b/up"], &["a/up"], &[]),
    ];
    assert_eq!(satisfied(&reading), []);
}

/// Our own generator, so the test needs no crate: xorshift64, from a
/// fixed seed.
struct Draw(u64);

impl Draw {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number in `0..below`.
    fn below(&mut self, below: usize) -> usize {
        (self.next() % below as u64) as usize
    }
}

/// A universe of programs that satisfies itself: each produces names no
/// other does, wants names others produce, and waits only on programs
/// made before it, so no waits loop.
fn universe(draw: &mut Draw) -> Vec<Program> {
    let count = 2 + draw.below(30);
    let mut programs: Vec<Program> = Vec::new();
    for n in 0..count {
        let made = 1 + draw.below(3);
        let produces: Vec<String> = (0..made).map(|m| format!("p{n}.n{m}")).collect();
        let mut wants = BTreeSet::new();
        let mut waits = BTreeSet::new();
        for (other, earlier) in programs.iter().enumerate() {
            if draw.below(3) == 0 {
                let name = earlier.produces[draw.below(earlier.produces.len())].clone();
                if other < n && draw.below(2) == 0 {
                    waits.insert(name);
                } else {
                    wants.insert(name);
                }
            }
        }
        programs.push(Program {
            name: format!("p{n}"),
            produces,
            wants: wants.into_iter().collect(),
            waits: waits.into_iter().collect(),
        });
    }
    // And reads of later programs' names, which never wait.
    for n in 0..count {
        if draw.below(4) == 0 {
            let other = draw.below(count);
            if other != n {
                let name = programs[other].produces[0].clone();
                programs[n].wants.push(name);
            }
        }
    }
    programs
}

/// Who wants (or waits on) each name.
fn wanting(programs: &[Program]) -> BTreeMap<String, BTreeSet<String>> {
    let mut by = BTreeMap::<String, BTreeSet<String>>::new();
    for program in programs {
        for name in program.wants.iter().chain(&program.waits) {
            by.entry(name.clone())
                .or_default()
                .insert(program.name.clone());
        }
    }
    by
}

/// Every program a wait can reach from `from`, through who produces what.
fn reach(programs: &[Program], from: &str) -> BTreeSet<String> {
    let producer = |name: &str| -> Vec<&str> {
        programs
            .iter()
            .filter(|p| p.produces.iter().any(|n| n == name))
            .map(|p| p.name.as_str())
            .collect()
    };
    let mut seen = BTreeSet::new();
    let mut next = vec![from.to_owned()];
    while let Some(at) = next.pop() {
        let Some(program) = programs.iter().find(|p| p.name == at) else {
            continue;
        };
        for wait in &program.waits {
            for to in producer(wait) {
                if to != at && seen.insert(to.to_owned()) {
                    next.push(to.to_owned());
                }
            }
        }
    }
    seen
}

const SEEDS: u64 = 2000;

/// Random universes, each whole, then broken three ways, one at a time:
/// whole, nothing is reported; with a producer taken away, exactly that
/// name for exactly those who want it; with a name produced twice,
/// exactly that name for exactly its two producers; with a loop of waits
/// closed, only loops, the two programs that close it among them, and
/// every program reported in one on a real loop.
#[test]
fn random_universes_report_exactly_what_was_broken() {
    let mut checked = 0;
    for seed in 1..=SEEDS {
        let mut draw = Draw(0x9e37_79b9_7f4a_7c15 ^ seed.wrapping_mul(0x2545_f491_4f6c_dd1d));
        let whole = universe(&mut draw);
        assert_eq!(satisfied(&whole), [], "seed {seed}: a whole universe");

        // A producer taken away.
        let wanted = wanting(&whole);
        if let Some((name, by)) = wanted.iter().nth(draw.below(wanted.len().max(1))) {
            let mut broken = whole.clone();
            for program in &mut broken {
                program.produces.retain(|n| n != name);
            }
            let expected: Vec<Unsatisfied> = by
                .iter()
                .map(|program| Unsatisfied {
                    program: program.clone(),
                    want: name.clone(),
                    reason: Reason::Unproduced,
                })
                .collect();
            assert_eq!(
                satisfied(&broken),
                expected,
                "seed {seed}: {name} unproduced"
            );
            checked += 1;
        }

        // A name produced twice: by a program made before anyone waiting on
        // it, so it closes no loop.
        let pick = draw.below(whole.len());
        let name = whole[pick].produces[0].clone();
        let first_waiter = whole
            .iter()
            .position(|p| p.waits.contains(&name))
            .unwrap_or(whole.len());
        if let Some(twice) = (0..first_waiter.min(whole.len())).find(|&n| n != pick) {
            let mut broken = whole.clone();
            broken[twice].produces.push(name.clone());
            let mut by = vec![whole[pick].name.clone(), whole[twice].name.clone()];
            by.sort();
            let expected: Vec<Unsatisfied> = by
                .iter()
                .map(|program| Unsatisfied {
                    program: program.clone(),
                    want: name.clone(),
                    reason: Reason::ProducedTwice(by.clone()),
                })
                .collect();
            assert_eq!(satisfied(&broken), expected, "seed {seed}: {name} twice");
            checked += 1;
        }

        // A loop of waits closed: a program waited on now waits back.
        let edges: Vec<(usize, usize, String)> = whole
            .iter()
            .enumerate()
            .flat_map(|(n, p)| {
                p.waits.iter().filter_map(move |w| {
                    let to = w[1..w.find('.')?].parse::<usize>().ok()?;
                    Some((n, to, w.clone()))
                })
            })
            .collect();
        if !edges.is_empty() {
            let (waiter, waited, _) = edges[draw.below(edges.len())].clone();
            let back = whole[waiter].produces[0].clone();
            let mut broken = whole.clone();
            broken[waited].waits.push(back);
            let found = satisfied(&broken);
            assert!(!found.is_empty(), "seed {seed}: a loop closed");
            let mut members = BTreeSet::new();
            for one in &found {
                let Reason::Loop(group) = &one.reason else {
                    panic!("seed {seed}: only loops, found {one:?}");
                };
                members.extend(group.iter().cloned());
                assert!(
                    reach(&broken, &one.program).contains(&one.program),
                    "seed {seed}: {} is reported in a loop it isn't on",
                    one.program
                );
            }
            assert!(
                members.contains(&whole[waiter].name) && members.contains(&whole[waited].name),
                "seed {seed}: the two that close it"
            );
            checked += 1;
        }
    }
    assert!(
        checked > SEEDS as usize * 2,
        "most seeds break all three ways"
    );
}

/// What a set leaves unsatisfied is told in the namespaces of the program
/// that has it, every program's namespace there, met or not.
#[test]
fn a_gap_is_told_in_its_programs_namespace() {
    let declared = |name: &str, lines: &str| {
        crate::Declaration::parse(
            name,
            &format!("description: a program for the test\npath: /bin/{name}\nuser: 1500\n{lines}"),
        )
        .unwrap()
    };
    let set = [
        declared(
            "a",
            "type:\n  - a.Thing.v1.state\npermission:\n  - r:b.Missing\n",
        ),
        declared("c", "type:\n  - c.Thing.v1.state\n"),
        declared("d", ""),
        declared("d-caller", ""),
    ];
    let found = super::by_namespace(&set);
    assert_eq!(found["a"], ["a wants b.Missing, which nothing produces"]);
    assert!(found["c"].is_empty());
    // A program writing no type is told under its own name.
    assert!(found["d"].is_empty());
    assert!(found["d.caller"].is_empty());
    assert!(found.keys().all(|name| protocol::names::is_namespace(name)));
    assert_eq!(set[3].name, "d-caller");
    super::check_program_namespaces(&set).unwrap();
    let collision = [
        declared("d-caller", ""),
        declared("other", "type:\n  - d.caller.Thing.v1.state\n"),
    ];
    assert!(super::check_program_namespaces(&collision).is_err());
}
