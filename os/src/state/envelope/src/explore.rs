// SPDX-License-Identifier: MPL-2.0

//! The explorer: [`step`] run over every order of events, up to a depth,
//! in the smallest world that shows every break the design names (its
//! model check: three members, two envelopes, a fork, a narrow signer and
//! one revoked partway, records an owner needs, a permanent one and a free
//! one, an intent). Each transition is checked against I1 to I7.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use crate::{Authority, Content, Digest, Event, Facts, Header, Node, Output, step};

/// What pki and trust say in the world: who may change what, who's
/// revoked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct World {
    /// Each signer's namespaces.
    pub permits: BTreeMap<String, BTreeSet<String>>,
    pub revoked: BTreeSet<String>,
}

impl Facts for World {
    fn permits(&self, signer: &str, id: &str) -> bool {
        let Some((namespace, _, _)) =
            protocol::record::RecordName::parse(id).map(|name| name.parts())
        else {
            return false;
        };
        self.permits
            .get(signer)
            .is_some_and(|namespaces| namespaces.contains(namespace))
    }

    fn revoked(&self, signer: &str) -> bool {
        self.revoked.contains(signer)
    }
}

/// What happened, kept beside a state to check what no state shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Ghost {
    /// Every header ever saved as a head.
    pub applied: BTreeSet<Digest>,
    /// The contents whose intent ran.
    pub ran: BTreeSet<Digest>,
}

/// One event the world can bring, or a revocation.
#[derive(Clone, Debug)]
// Moves live only in the explorer's paths, a few dozen at a time.
#[allow(clippy::large_enum_variant)]
pub enum Move {
    Event(Event),
    Revoke(String),
}

/// A step that may be bent, to prove the checks catch a break.
pub type Stepper = fn(&mut Node, Event, &World) -> Vec<Output>;

/// The rules as they ship.
pub fn shipped(node: &mut Node, event: Event, world: &World) -> Vec<Output> {
    step(node, event, world)
}

/// The first broken invariant over every order of `moves` up to `depth`
/// events, from `start`, with the path that breaks it.
pub fn explore(
    start: &Node,
    world: &World,
    moves: &[Move],
    depth: usize,
    stepper: Stepper,
) -> Result<Vec<Node>, (String, Vec<Move>)> {
    // Each content as the world sent it, which the checks judge by, not
    // the node's copy.
    let sent: BTreeMap<Digest, Content> = moves
        .iter()
        .filter_map(|m| match m {
            Move::Event(Event::Content(content)) => Some((content.digest, content.clone())),
            _ => None,
        })
        .collect();
    let headers: Vec<Header> = moves
        .iter()
        .filter_map(|m| match m {
            Move::Event(Event::Header(header)) => Some(header.clone()),
            _ => None,
        })
        .collect();
    let mut seen: HashSet<(Node, World, Ghost)> = HashSet::new();
    let mut queue = VecDeque::new();
    queue.push_back((
        start.clone(),
        world.clone(),
        Ghost::default(),
        Vec::<Move>::new(),
    ));
    seen.insert((start.clone(), world.clone(), Ghost::default()));
    while let Some((node, world, ghost, path)) = queue.pop_front() {
        if path.len() >= depth {
            continue;
        }
        for m in moves {
            let mut next = node.clone();
            let mut world = world.clone();
            let mut ghost = ghost.clone();
            let outputs = match m {
                Move::Revoke(signer) => {
                    world.revoked.insert(signer.clone());
                    Vec::new()
                }
                Move::Event(event) => stepper(&mut next, event.clone(), &world),
            };
            let mut path = path.clone();
            path.push(m.clone());
            if let Err(why) = check(
                &node,
                &next,
                m,
                &outputs,
                &world,
                (&sent, &headers),
                &mut ghost,
            ) {
                return Err((why, path));
            }
            if seen.insert((next.clone(), world.clone(), ghost.clone())) {
                queue.push_back((next, world, ghost, path));
            }
        }
    }
    Ok(seen.into_iter().map(|(node, _, _)| node).collect())
}

/// I1 to I7 over one transition.
fn check(
    before: &Node,
    after: &Node,
    m: &Move,
    outputs: &[Output],
    world: &World,
    (sent, headers): (&BTreeMap<Digest, Content>, &[Header]),
    ghost: &mut Ghost,
) -> Result<(), String> {
    let committed = after.unsaved.as_deref().filter(|n| !n.is_empty());
    let changed_head = committed.filter(|n| before.live.heads.get(*n) != after.live.heads.get(*n));
    // I1: a record changes only through its authority, or break-glass.
    for (id, was) in &before.live.records {
        let now = after.live.records.get(id);
        if now.map(|r| &r.spec) == Some(&was.spec) {
            continue;
        }
        let through = match (&was.authority, m) {
            (_, Move::Event(Event::BreakGlass { .. } | Event::Reboot)) => true,
            (Some(Authority::Envelope(name)), _) => changed_head == Some(name.as_str()),
            (Some(Authority::Node), Move::Event(Event::Local { .. })) => true,
            (Some(Authority::Node), _) => changed_head.is_some(),
            (None, _) => false,
        };
        if !through {
            return Err(format!("I1: {id} changed outside its authority"));
        }
    }
    // I2: a node applies only what R3 accepts.
    if let Some(name) = changed_head {
        let head = &after.live.heads[name];
        let header = &after.headers[&head.header];
        if world.revoked(&header.signer) {
            return Err(format!(
                "I2: applied {name} serial {} from a revoked signer",
                head.serial
            ));
        }
        if let Some(content) = sent.get(&head.content)
            && header.lists(&after.me)
            && !header.except.contains(&after.me)
            && let Some(id) = content
                .changes()
                .find(|id| !world.permits(&header.signer, id))
        {
            return Err(format!(
                "I2: applied {id}, which {} may not change",
                header.signer
            ));
        }
        // I5: only after every member ahead is proven.
        if sent.contains_key(&head.content)
            && header.lists(&after.me)
            && !header.except.contains(&after.me)
        {
            // The header as it was signed, whatever the node made of it.
            let signed = headers
                .iter()
                .find(|h| {
                    (&h.name, h.serial, &h.parents, h.content)
                        == (&header.name, header.serial, &header.parents, header.content)
                })
                .unwrap_or(header);
            let ahead = crate::ahead(before, signed);
            if let Some(m) = ahead
                .iter()
                .find(|m| !after.proven.contains(&((*m).clone(), head.content)))
            {
                return Err(format!("I5: applied {name} before {m} was proven"));
            }
        }
    }
    // I3: a saved head never goes down.
    for (name, was) in &before.saved.heads {
        if after
            .saved
            .heads
            .get(name)
            .is_none_or(|now| now.serial < was.serial)
        {
            return Err(format!(
                "I3: {name}'s head went down from serial {}",
                was.serial
            ));
        }
    }
    // I4: never two serials made from one parent.
    for head in after.saved.heads.values() {
        ghost.applied.insert(head.header);
    }
    let applied: Vec<&Header> = ghost
        .applied
        .iter()
        .filter_map(|d| after.headers.get(d))
        .collect();
    for (i, a) in applied.iter().enumerate() {
        for b in &applied[i + 1..] {
            if a.name == b.name && a.parents.iter().any(|p| b.parents.contains(p)) {
                return Err(format!(
                    "I4: applied serials {} and {}, made from one parent",
                    a.serial, b.serial
                ));
            }
        }
    }
    for output in outputs {
        match output {
            // I6: an intent at most once per content.
            Output::Run { content, .. } => {
                if !ghost.ran.insert(*content) {
                    return Err("I6: an intent ran twice".to_owned());
                }
            }
            // I7: a result only for a saved apply.
            Output::Applied { name, content } | Output::Proven { name, content } => {
                if after.saved.heads.get(name).map(|h| h.content) != Some(*content) {
                    return Err(format!("I7: a result for {name} that isn't saved"));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The smallest world: this node `a`, members `b` and `c`; envelope
/// `resolver` with serials 1, 2 and a sibling 2 from one parent, and 3
/// joining them; envelope `ntp` wanting the same record; signer `ops`,
/// who may change `network` and `node`, and `narrow`, only `time`.
pub fn smallest() -> (Node, World, Vec<Move>) {
    let me = Node::new("a", &["a", "b", "c"]);
    let world = World {
        permits: BTreeMap::from([
            (
                "ops".to_owned(),
                BTreeSet::from(["network".to_owned(), "trust".to_owned(), "node".to_owned()]),
            ),
            ("narrow".to_owned(), BTreeSet::from(["time".to_owned()])),
        ]),
        revoked: BTreeSet::new(),
    };
    let documents = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(id, spec)| ((*id).to_owned(), (*spec).to_owned()))
            .collect()
    };
    let resolver = "network.Resolver.v1.configuration";
    let link = "network.Link.v1.configuration/eth0";
    let revocation = "trust.Revocation.v1.configuration/old";
    let digest = |n: &str| Digest::of(n.as_bytes());
    let one = Content {
        digest: digest("one"),
        documents: documents(&[(resolver, "x"), (link, "up")]),
        permanent: BTreeSet::new(),
        intent: None,
    };
    let two = Content {
        digest: digest("two"),
        documents: documents(&[(resolver, "y"), (revocation, "r")]),
        permanent: BTreeSet::from([revocation.to_owned()]),
        intent: None,
    };
    let sibling = Content {
        digest: digest("sibling"),
        documents: documents(&[(resolver, "z")]),
        permanent: BTreeSet::new(),
        intent: None,
    };
    let reboot = Content {
        digest: digest("reboot"),
        documents: BTreeMap::new(),
        permanent: BTreeSet::new(),
        intent: Some("node.Reboot.v1.action".to_owned()),
    };
    let header =
        |serial, parents: Vec<Digest>, content: &Content, signer: &str, except: &[&str]| Header {
            name: "resolver".to_owned(),
            serial,
            parents,
            members: None,
            except: except.iter().map(|m| (*m).to_owned()).collect(),
            content: content.digest,
            waves: content.intent.is_none().then_some(1),
            soak: "10m".to_owned(),
            signer: signer.to_owned(),
        };
    let h1 = header(1, vec![], &one, "ops", &[]);
    let h2 = header(2, vec![h1.digest()], &two, "ops", &[]);
    let fork = header(2, vec![h1.digest()], &sibling, "narrow", &[]);
    let h3 = header(3, vec![h2.digest(), fork.digest()], &one, "ops", &["a"]);
    let ntp = Header {
        name: "ntp".to_owned(),
        serial: 1,
        parents: vec![],
        members: Some(vec!["a".to_owned()]),
        except: vec![],
        content: reboot.digest,
        waves: None,
        soak: "10m".to_owned(),
        signer: "ops".to_owned(),
    };
    let mut moves: Vec<Move> = [h1, h2, fork, h3, ntp]
        .into_iter()
        .map(|h| Move::Event(Event::Header(h)))
        .collect();
    for content in [&one, &two, &sibling, &reboot] {
        moves.push(Move::Event(Event::Content(content.clone())));
        for member in ["b", "c"] {
            moves.push(Move::Event(Event::Proven {
                member: member.to_owned(),
                content: content.digest,
            }));
        }
    }
    moves.extend([
        Move::Event(Event::Local {
            id: resolver.to_owned(),
            spec: Some("x".to_owned()),
        }),
        Move::Event(Event::Local {
            id: resolver.to_owned(),
            spec: Some("w".to_owned()),
        }),
        Move::Event(Event::BreakGlass {
            id: resolver.to_owned(),
            spec: "b".to_owned(),
        }),
        Move::Event(Event::Clear {
            id: resolver.to_owned(),
        }),
        Move::Event(Event::Save),
        Move::Event(Event::Soaked {
            name: "resolver".to_owned(),
        }),
        Move::Event(Event::Reboot),
        Move::Revoke("narrow".to_owned()),
    ]);
    (me, world, moves)
}
