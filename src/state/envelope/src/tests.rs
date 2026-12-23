// SPDX-License-Identifier: MPL-2.0

use crate::explore::{Move, World, explore, shipped, smallest};
use crate::{Authority, Event, Node, Output, order, step};

/// The model check (T25): I1 to I7 hold in every state the smallest world
/// reaches, in every order of its events.
#[test]
fn every_order_of_events_keeps_every_invariant() {
    let (node, world, moves) = smallest();
    let depth = std::env::var("ENVELOPE_DEPTH")
        .ok()
        .and_then(|d| d.parse().ok())
        .unwrap_or(5);
    match explore(&node, &world, &moves, depth, shipped) {
        Ok(states) => {
            // The world reaches what the rules are about, or proves nothing.
            let resolver = |n: &Node| n.saved.heads.get("resolver").map(|h| h.serial);
            let reached = |what: &str, found: bool| assert!(found, "no state reached {what}");
            reached(
                "serial 1 saved",
                states.iter().any(|n| resolver(n) == Some(1)),
            );
            reached(
                "serial 2 saved",
                states.iter().any(|n| resolver(n) == Some(2)),
            );
            reached(
                "the intent run",
                states.iter().any(|n| !n.saved.ran.is_empty()),
            );
            reached(
                "a record held by an envelope",
                states.iter().any(|n| {
                    n.saved
                        .records
                        .values()
                        .any(|r| matches!(r.authority, Some(Authority::Envelope(_))))
                }),
            );
            if depth >= 7 {
                reached(
                    "the fork joined and this node excepted",
                    states.iter().any(|n| resolver(n) == Some(3)),
                );
            }
            assert!(states.len() > 1000, "only {} states", states.len());
        }
        Err((why, path)) => panic!("{why}\nafter: {path:#?}"),
    }
}

/// The explorer finds breaks: each check fails when the rules are bent
/// the way the design's breaks bend them.
#[test]
fn the_explorer_finds_a_bent_rule() {
    let (node, world, moves) = smallest();
    // M1: a node that takes every signer at its word.
    fn trusting(node: &mut Node, event: Event, _: &World) -> Vec<Output> {
        let everyone = World {
            permits: ["ops", "narrow"]
                .map(|s| {
                    (
                        s.to_owned(),
                        ["network", "trust", "node", "time"]
                            .map(str::to_owned)
                            .into(),
                    )
                })
                .into(),
            revoked: Default::default(),
        };
        step(node, event, &everyone)
    }
    let (why, _) = explore(&node, &world, &moves, 5, trusting).unwrap_err();
    assert!(why.starts_with("I2"), "{why}");
    // M3: a result before the save.
    fn hasty(node: &mut Node, event: Event, world: &World) -> Vec<Output> {
        let mut out = step(node, event, world);
        if let Some(name) = node.unsaved.clone().filter(|n| !n.is_empty()) {
            let content = node.live.heads[&name].content;
            out.push(Output::Applied { name, content });
        }
        out
    }
    let (why, _) = explore(&node, &world, &moves, 5, hasty).unwrap_err();
    assert!(why.starts_with("I7"), "{why}");
    // A node that doesn't wait for its wave.
    fn impatient(node: &mut Node, event: Event, world: &World) -> Vec<Output> {
        let event = match event {
            Event::Header(header) => Event::Header(crate::Header {
                waves: None,
                ..header
            }),
            event => event,
        };
        step(node, event, world)
    }
    let (why, _) = explore(&node, &world, &moves, 5, impatient).unwrap_err();
    assert!(why.starts_with("I5"), "{why}");
    // A head that isn't persisted.
    fn forgetful(node: &mut Node, event: Event, world: &World) -> Vec<Output> {
        let reboot = event == Event::Reboot;
        let out = step(node, event, world);
        if reboot {
            node.saved.heads.clear();
            node.live.heads.clear();
        }
        out
    }
    let (why, _) = explore(&node, &world, &moves, 5, forgetful).unwrap_err();
    assert!(why.starts_with("I3"), "{why}");
}

/// R7: a record the node holds with the same spec is adopted; another
/// spec refuses the envelope whole, naming who holds it.
#[test]
fn an_envelope_adopts_an_equal_record_and_is_refused_by_another() {
    let (_, world, moves) = smallest();
    let events: Vec<Event> = moves
        .into_iter()
        .filter_map(|m| match m {
            Move::Event(e) => Some(e),
            Move::Revoke(_) => None,
        })
        .collect();
    let (h1, one) = (events[0].clone(), events[5].clone());
    let resolver = "network/network.Resolver.v1.configuration/default";
    for (spec, adopted) in [("x", true), ("w", false)] {
        let mut node = Node::new("a", &["a"]);
        step(
            &mut node,
            Event::Local {
                id: resolver.to_owned(),
                spec: Some(spec.to_owned()),
            },
            &world,
        );
        step(&mut node, Event::Save, &world);
        step(&mut node, h1.clone(), &world);
        let out = step(&mut node, one.clone(), &world);
        let authority = node.live.records[resolver].authority.clone();
        if adopted {
            assert_eq!(
                authority,
                Some(Authority::Envelope("resolver".to_owned())),
                "{out:?}"
            );
        } else {
            assert_eq!(authority, Some(Authority::Node));
            assert!(
                out.contains(&Output::Refused {
                    name: "resolver".to_owned(),
                    why: format!("{resolver} is held by the node with another spec"),
                }),
                "{out:?}"
            );
        }
    }
}

/// R12, T21: the order hangs on the content, so a new serial of the same
/// content keeps it.
#[test]
fn the_order_follows_the_content_alone() {
    let members: Vec<String> = ["a", "b", "c", "d"].map(str::to_owned).into();
    let content = crate::Digest::of(b"content");
    assert_eq!(order(content, &members), order(content, &members));
    let mut reversed = members.clone();
    reversed.reverse();
    assert_eq!(order(content, &members), order(content, &reversed));
}

/// A header reads back as written, and nothing else reads as one.
#[test]
fn a_header_reads_back_as_written() {
    let header = crate::Header {
        name: "resolver".to_owned(),
        serial: 4,
        parents: vec![crate::Digest::of(b"3")],
        members: Some(vec!["jetson".to_owned(), "spark".to_owned()]),
        except: vec!["spark".to_owned()],
        content: crate::Digest::of(b"content"),
        waves: Some(2),
        soak: "10m".to_owned(),
        signer: "ops".to_owned(),
    };
    assert_eq!(crate::Header::parse(&header.encode()), Ok(header.clone()));
    let all = crate::Header {
        members: None,
        ..header.clone()
    };
    assert_eq!(crate::Header::parse(&all.encode()), Ok(all));
    // A plain apply's text is never a header (M9).
    assert!(crate::Header::parse("api:\n  namespace: network\n").is_err());
    let twice = header
        .encode()
        .replace("signer ops\n", "signer ops\nsigner ops\n");
    assert!(crate::Header::parse(&twice).is_err());
}
