// SPDX-License-Identifier: MPL-2.0

//! The Engine governs a fresh command slot. The experiment supplies the
//! pump and the grower's promise. Solve the four-state game from its
//! transitions alone and follow individual runs until a cycle repeats.

use super::{DOSE, grant, irrigation};
use ouro::{Address, Change, Record, Right, Value};

const TANK: usize = 3;
type Levels = [bool; TANK + 1];

fn command(amount: u64) -> usize {
    let (mut engine, owner, grower) = irrigation();
    let key = Address::new(DOSE, "pump");
    grant(&mut engine, &owner, &grower, Right::Operate(key.clone()));
    grant(&mut engine, &owner, &owner, Right::See(key.clone()));
    grant(&mut engine, &owner, &owner, Right::Inspect(key.clone()));
    assert!(engine.ring(&[&grower]).may_operate(&key, None));
    let request = Record::new(key.clone()).with("amount", Value::Count(amount));
    engine.apply(&[&grower], Change::put(request)).unwrap();
    let view = engine.ring(&[&owner]).view();
    let Value::Count(written) = view.get(&key).unwrap().fields()["amount"] else {
        panic!("missing dose")
    };
    usize::try_from(written).unwrap()
}

struct Effect {
    safe: bool,
    delivered: bool,
    next: [usize; 2],
}

fn pump(level: usize, requested: usize) -> Effect {
    let drawn = requested.min(level);
    let left = level - drawn;
    let next = match left {
        0 => [0, 1],
        _ => [(left + 1).min(TANK); 2],
    };
    Effect {
        safe: drawn == requested && drawn <= 1,
        delivered: drawn > 0,
        next,
    }
}

// Start with all levels as candidates for recurring service. From which
// can we force one safe delivery back into the candidates in finite time?
// Grow that set from empty, then use it as the next, smaller candidate set.
fn winning(commands: &[usize]) -> Levels {
    let mut candidates = [true; TANK + 1];
    loop {
        let mut reachable = [false; TANK + 1];
        loop {
            let more = std::array::from_fn(|level| {
                commands.iter().any(|&amount| {
                    let effect = pump(level, amount);
                    let target = if effect.delivered {
                        &candidates
                    } else {
                        &reachable
                    };
                    effect.safe && effect.next.iter().all(|&next| target[next])
                })
            });
            if more == reachable {
                break;
            }
            reachable = more;
        }
        if candidates == reachable {
            return candidates;
        }
        candidates = reachable;
    }
}

#[derive(Clone, Copy)]
struct Day {
    amount: usize,
    rain: usize,
}

fn compare_run(start: usize, days: [Day; 4], viable: &Levels) {
    let mut level = start;
    let mut safe = true;
    let mut preserved = true;
    let mut timely = true;
    let mut deliveries = 0;
    let mut visited = [[None; TANK + 1]; 4];
    let mut phase = 0;
    // Compare the delivery count at two visits to the same state and
    // schedule position. An earlier delivery cannot count for the cycle.
    let live = loop {
        if let Some(previous) = visited[phase][level] {
            break deliveries > previous;
        }
        visited[phase][level] = Some(deliveries);
        let day = days[phase];
        let effect = pump(level, day.amount);
        safe &= effect.safe;
        preserved &= effect.next.iter().all(|&next| viable[next]);
        deliveries += usize::from(effect.delivered);
        level = effect.next[day.rain];
        phase = (phase + 1).min(days.len() - 1);
        // Check the next day even on the edge that closes the cycle.
        timely &= effect.delivered || pump(level, days[phase].amount).delivered;
    };
    let amounts: String = days.map(|d| d.amount.to_string()).concat();
    let rain: String = days.map(|d| d.rain.to_string()).concat();
    let tomorrow = pump(start, days[0].amount).next[days[0].rain];
    println!(
        "{start}\t{amounts}\t{rain}\t{}\t{tomorrow}\t{level}\t{safe}\t{live}\t{preserved}\t{timely}",
        viable[start]
    );
}

pub fn compare() {
    let amounts = [0, 1, 2].map(command);
    let viable = winning(&amounts);
    let days = [0, 1]
        .into_iter()
        .flat_map(|rain| amounts.map(|amount| Day { amount, rain }))
        .collect::<Vec<_>>();
    println!("start\tcommands\train\tviable\ttomorrow\tsettled\tsafe\tlive\tpreserved\ttimely");
    for start in 0..=TANK {
        for &a in &days {
            for &b in &days {
                for &c in &days {
                    for &d in &days {
                        compare_run(start, [a, b, c, d], &viable);
                    }
                }
            }
        }
    }
}
