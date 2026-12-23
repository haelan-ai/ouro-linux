// SPDX-License-Identifier: MPL-2.0

//! A two-day absence. Compare what the operator can guarantee before
//! the weather unfolds with what a reader can establish afterward.

use super::{ABC, DOSE, grant, irrigation};
use ouro::{Address, Change, Engine, Record, Refusal, Right, Schema, Shape, Value, VerifiedImage};
use std::collections::BTreeMap;

// Each setting commands a single dose on the indicated day. Ask the
// Engine for the two decisions independently of the amount in the tank.
fn permissions(grants: usize) -> [bool; 2] {
    let (mut engine, owner, grower) = irrigation();
    std::array::from_fn(|day| {
        let key = Address::new(DOSE, ["first", "second"][day]);
        if grants & (1 << day) != 0 {
            grant(&mut engine, &owner, &grower, Right::Operate(key.clone()));
        }
        let request = Record::new(key).with("amount", Value::Count(1));
        match engine.apply(&[&grower], Change::put(request)) {
            Ok(_) => true,
            Err(Refusal::Denied) => false,
            Err(other) => panic!("unexpected refusal: {other:?}"),
        }
    })
}

const SENSORS: [&str; 4] = ["hidden", "low", "status", "level"];
type Readings = BTreeMap<i8, [Option<Value>; 4]>;

fn in_range(level: i8) -> bool {
    (1..=3).contains(&level)
}

// Identical addresses in separate installations. Each reader sees only
// its instrument. Signed balances use decimal text. The two indicators
// are flags, and a reader with visibility alone gets no field at all.
fn observe(level: i8) -> [Option<Value>; 4] {
    let (mut engine, owner) =
        Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
    let flag = "garden.Indicator.v1.state";
    let meter = "garden.Balance.v1.state";
    for (ty, shape) in [(flag, Shape::Flag), (meter, Shape::Text)] {
        let schema = Schema::new(ty, "An evening reading.").field("value", shape);
        engine.apply(&[&owner], Change::Define(schema)).unwrap();
    }
    let gauge = Address::new(meter, "balance");
    let low = Address::new(flag, "low");
    let status = Address::new(flag, "status");
    for (key, value) in [
        (&gauge, Value::Text(level.to_string())),
        (&low, Value::Flag(level <= 1)),
        (&status, Value::Flag(in_range(level))),
    ] {
        grant(&mut engine, &owner, &owner, Right::Operate(key.clone()));
        let reading = Record::new(key.clone()).with("value", value);
        engine.apply(&[&owner], Change::put(reading)).unwrap();
    }
    let keys = [&gauge, &low, &status, &gauge];
    std::array::from_fn(|index| {
        let reader = engine.enroll(&owner, SENSORS[index]).unwrap();
        let key = keys[index];
        grant(&mut engine, &owner, &reader, Right::See(key.clone()));
        if index != 0 {
            grant(&mut engine, &owner, &reader, Right::Inspect(key.clone()));
        }
        let view = engine.ring(&[&reader]).view();
        let field = view.get(key).unwrap().fields().get("value").cloned();
        assert_eq!(field.is_some(), index != 0);
        field
    })
}

// Plan order is neither day, second only, first only, both days.
const PLANS: [(i8, i8); 4] = [(0, 0), (0, 1), (1, 0), (1, 1)];

struct Weather {
    levels: [(i8, i8); 4],
    success: [bool; 4],
}

impl Weather {
    fn new(index: usize) -> Self {
        let changes = [-2, -1, 0, 1];
        let levels = PLANS.map(|(a, b)| {
            let first = 2 + changes[index / 4] + a;
            (first, first + changes[index % 4] + b)
        });
        let success = levels.map(|(x, y)| in_range(x) && in_range(y));
        Self { levels, success }
    }

    fn results(&self) -> String {
        self.success
            .map(|s| if s { '1' } else { '0' })
            .iter()
            .collect()
    }

    fn options(&self, grants: [bool; 2], supply: i8) -> [bool; 4] {
        std::array::from_fn(|i| {
            let (a, b) = PLANS[i];
            self.success[i] && a + b <= supply && (a == 0 || grants[0]) && (b == 0 || grants[1])
        })
    }
}

struct Forecast<'a> {
    left: &'a Weather,
    right: &'a Weather,
    readings: &'a Readings,
}

impl Forecast<'_> {
    fn observable(&self, first: usize, second: usize) -> bool {
        (0..PLANS.len()).all(|i| {
            let (x, y) = self.left.levels[i];
            let (u, v) = self.right.levels[i];
            self.left.success[i] == self.right.success[i]
                || self.readings[&x][first] != self.readings[&u][first]
                || self.readings[&y][second] != self.readings[&v][second]
        })
    }

    // Group the surviving plans by their first action. If the readings
    // match, the second action has to come from the intersection.
    fn feasible(&self, first: usize, left: [bool; 4], right: [bool; 4]) -> bool {
        [0, 2].into_iter().any(|i| {
            let x = self.left.levels[i].0;
            let u = self.right.levels[i].0;
            if self.readings[&x][first] == self.readings[&u][first] {
                (left[i] && right[i]) || (left[i + 1] && right[i + 1])
            } else {
                (left[i] || left[i + 1]) && (right[i] || right[i + 1])
            }
        })
    }

    fn rows(&self, u: usize, v: usize, rights: &[[bool; 2]; 4]) {
        let worlds = [self.left, self.right];
        let adequate = worlds.iter().all(|w| w.success[1..].iter().all(|&ok| ok));
        let necessary = worlds.iter().all(|w| !w.success[0]);
        let scores = format!(
            "{}\t{}\t{adequate}\t{necessary}",
            self.left.results(),
            self.right.results()
        );
        for (grants, &permission) in rights.iter().enumerate() {
            for supply in 0..=2 {
                let [mut left, mut right] = worlds.map(|w| w.options(permission, supply));
                let hindsight = left.contains(&true) && right.contains(&true);
                let fixed = (0..PLANS.len()).any(|i| left[i] && right[i]);
                let adaptive = std::array::from_fn::<_, 4, _>(|a| self.feasible(a, left, right));
                // Requiring a delivery rules out the first plan.
                left[0] = false;
                right[0] = false;
                for (a, first) in SENSORS.iter().enumerate() {
                    let feasible = adaptive[a];
                    let compliant = self.feasible(a, left, right);
                    for (b, second) in SENSORS.iter().enumerate() {
                        let visible = self.observable(a, b);
                        println!(
                            "{u}\t{v}\t{grants}\t{supply}\t{first}\t{second}\t{scores}\t{visible}\t{hindsight}\t{fixed}\t{feasible}\t{compliant}"
                        );
                    }
                }
            }
        }
    }
}

pub fn compare() {
    let rights = std::array::from_fn(permissions);
    let patterns: [Weather; 16] = std::array::from_fn(Weather::new);
    let readings = (-2..=6).map(|level| (level, observe(level))).collect();
    println!(
        "u\tv\tgrants\tsupply\tfirst\tsecond\tleft\tright\tadequate\tnecessary\tobservable\thindsight\tfixed\tadaptive\tcompliant"
    );
    for (u, left) in patterns.iter().enumerate() {
        for (v, right) in patterns.iter().enumerate().skip(u) {
            Forecast {
                left,
                right,
                readings: &readings,
            }
            .rows(u, v, &rights);
        }
    }
}
