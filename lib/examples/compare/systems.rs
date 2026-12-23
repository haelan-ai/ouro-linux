// SPDX-License-Identifier: MPL-2.0

//! Three records are enough to distinguish a direct path, an indirect path and a
//! cycle. We ask what each reader sees and what each can operate. Compare with
//! proofs/Cases/Systems.lean.
use super::{NODE, grant, part, setup};
use ouro::{Address, Change, Identity, Right, Value};

// There are six possible directed connections between distinct records. The
// position of a pair here determines its bit in both implementations.
const EDGES: [(usize, usize); 6] = [(0, 1), (0, 2), (1, 0), (1, 2), (2, 0), (2, 1)];

fn bits<T>(items: &[T], check: impl Fn(&T) -> bool) -> u8 {
    items
        .iter()
        .enumerate()
        .fold(0, |mask, (i, item)| mask | (u8::from(check(item)) << i))
}

pub fn compare() {
    let keys = ["a", "b", "c"].map(|id| Address::new(NODE, id));
    let [a, b, c] = keys.each_ref();
    println!(
        "links\tentries\tprofile\treport\tvisible\tmemberships\tpositive\tnegative\toperable\trouted"
    );
    // 1. Use six bits to enumerate all 64 graphs. A set bit means the
    // corresponding directed connection exists.
    for graph in 0u8..64 {
        let children = |from| {
            EDGES
                .iter()
                .enumerate()
                .filter(|(i, (x, _))| *x == from && graph & (1 << i) != 0)
                .map(|(_, (_, to))| keys[*to].clone())
                .collect::<Vec<_>>()
        };
        // 2. Choose the visible records separately from the actual graph. A
        // permission profile varies the chain and which rights are missing.
        for entries in 0u8..8 {
            for profile in 0..8 {
                let (mut engine, owner) = setup(&keys);
                let first = engine.enroll(&owner, "first").unwrap();
                let second = engine.enroll(&owner, "second").unwrap();
                let chain: &[&Identity] = match profile {
                    0 | 1 => &[&first],
                    2..=6 => &[&first, &second],
                    _ => &[],
                };
                for (i, k) in keys.iter().enumerate() {
                    engine
                        .apply(
                            &[&owner],
                            Change::put(part(k, children(i), Value::Flag(false))),
                        )
                        .unwrap();
                }
                // 3. Start with the available grants and remove selected ones
                // below. In the two-participant cases the second participant can
                // restrict what the pair may do together.
                let mut rights = vec![
                    Right::Operate(a.clone()),
                    Right::Inspect(c.clone()),
                    Right::Operate(c.clone()),
                ];
                rights.extend(
                    keys.iter()
                        .enumerate()
                        .filter(|(i, _)| entries & (1 << i) != 0)
                        .map(|(_, k)| Right::See(k.clone())),
                );
                rights.extend(EDGES.map(|(x, y)| Right::Link(keys[x].clone(), keys[y].clone())));
                for right in rights {
                    if profile != 0 || right != Right::Operate(c.clone()) {
                        grant(&mut engine, &owner, &first, right.clone());
                    }
                    let excluded = match profile {
                        2 => right == Right::Operate(c.clone()),
                        3 => right == Right::Inspect(c.clone()),
                        4 => right == Right::Link(b.clone(), c.clone()),
                        5 => right == Right::See(b.clone()),
                        6 => right == Right::Link(a.clone(), c.clone()),
                        _ => false,
                    };
                    if !excluded {
                        grant(&mut engine, &owner, &second, right);
                    }
                }
                // 4. Change a single private fact while keeping the graph and
                // grants fixed. With inspection withheld, neither value should be
                // observable.
                for report in [false, true] {
                    engine
                        .apply(
                            &[&owner],
                            Change::put(part(c, children(2), Value::Flag(report))),
                        )
                        .unwrap();
                    let ring = engine.ring(chain);
                    let shown = ring.view().below(a);
                    let visible = bits(&keys, |key| shown.get(key).is_some());
                    let memberships = bits(&EDGES, |&(x, y)| {
                        shown
                            .get(&keys[x])
                            .is_some_and(|r| r.members().any(|to| to == &keys[y]))
                    });
                    let observed = shown.get(c).and_then(|r| r.fields().get("report"));
                    // 5. Encode true and false separately. Two unset bits
                    // represent a hidden report. Reporting false for a missing
                    // value would conceal a disclosure bug.
                    let positive = observed == Some(&Value::Flag(true));
                    let negative = observed == Some(&Value::Flag(false));
                    let operable = bits(&keys, |key| ring.may_operate(key, None));
                    let routed = bits(&keys, |key| ring.may_operate(key, Some(a)));
                    println!(
                        "{graph}\t{entries}\t{profile}\t{report}\t{visible}\t{memberships}\t{positive}\t{negative}\t{operable}\t{routed}"
                    );
                }
            }
        }
    }
}
