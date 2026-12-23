// SPDX-License-Identifier: MPL-2.0

//! Each run gets its own Engine. The only way to supply the simulated
//! replies is to consume a plan with the forecast already on file.

use crate::{ABC, grant};
use ouro::{
    Address, Change, Engine, Form, Identity, Record, Right, Schema, Shape, Statement, Value,
    VerifiedImage, standard,
};

const FORECAST: &str = "lab.Forecast.v1.state";
const READING: &str = "lab.Reading.v1.state";
const TESTS: [&str; 4] = ["probea", "probeb", "appa", "appb"];
type Values = [u64; 4];
type Snapshot = [Statement; 4];

pub(super) struct Plan {
    engine: Engine,
    owner: Identity,
    instruments: [Identity; 2],
    before: Snapshot,
}

pub(super) struct Trial {
    plan: Plan,
    after: [Snapshot; 2],
}

fn record(key: &Address, values: Values) -> Record {
    TESTS
        .into_iter()
        .zip(values)
        .fold(Record::new(key.clone()), |r, (field, n)| {
            r.with(field, Value::Count(n))
        })
}

fn capture(engine: &Engine, owner: &Identity, key: &Address, form: Form) -> Snapshot {
    let chain = [owner];
    let ring = engine.ring(&chain);
    TESTS.map(|test| {
        let s = ring.statement(key, test).unwrap();
        assert_eq!(s.form(), form);
        s
    })
}

impl Plan {
    pub(super) fn file(predictions: Values) -> Self {
        let (mut engine, owner) =
            Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
        let instruments = ["first", "second"].map(|name| engine.enroll(&owner, name).unwrap());

        for (kind, form, term) in [
            (FORECAST, Form::Hypothesis, "hypothesis"),
            (READING, Form::Observation, "observation"),
        ] {
            let mut schema = Schema::new(kind, "Four tests of name resolution.").versioned();
            for test in TESTS {
                schema = schema.statement(test, Shape::Count, form);
            }
            if form == Form::Observation {
                schema = schema.fresh_for(2).unwrap();
            }
            let layout = schema.address();
            engine.apply(&[&owner], Change::Define(schema)).unwrap();
            for right in [Right::See(layout.clone()), Right::Inspect(layout.clone())] {
                grant(&mut engine, &owner, &owner, right);
            }
            for name in ["state", term, "change"] {
                grant(
                    &mut engine,
                    &owner,
                    &owner,
                    Right::Link(layout.clone(), standard::key(name).address()),
                );
            }
        }

        let forecast = Address::new(FORECAST, "paths");
        for (writer, key) in [
            (&owner, forecast.clone()),
            (&instruments[0], Address::new(READING, "first")),
            (&instruments[1], Address::new(READING, "second")),
        ] {
            for right in [
                Right::See(key.clone()),
                Right::Track(key.clone()),
                Right::Inspect(key.clone()),
            ] {
                grant(&mut engine, &owner, &owner, right);
            }
            if writer.name() != owner.name() {
                for right in [Right::See(key.clone()), Right::Track(key.clone())] {
                    grant(&mut engine, &owner, writer, right);
                }
            }
            grant(&mut engine, &owner, writer, Right::Operate(key));
        }
        engine
            .apply(&[&owner], Change::create(record(&forecast, predictions)))
            .unwrap();
        let before = capture(&engine, &owner, &forecast, Form::Hypothesis);
        Self {
            engine,
            owner,
            instruments,
            before,
        }
    }

    pub(super) fn observe(mut self, replies: [Values; 2]) -> Trial {
        let after = std::array::from_fn(|i| {
            let writer = &self.instruments[i];
            let key = Address::new(READING, writer.name());
            self.engine
                .apply(&[writer], Change::create(record(&key, replies[i])))
                .unwrap();
            capture(&self.engine, &self.owner, &key, Form::Observation)
        });
        Trial { plan: self, after }
    }
}

impl Trial {
    // The snapshots select exact editions. Even a same-value rewrite
    // cannot take the place of the statements filed for this trial.
    pub(super) fn review(&self) -> Option<[Values; 3]> {
        let chain = [&self.plan.owner];
        let ring = self.plan.engine.ring(&chain);
        let mut result = [[0; 4]; 3];
        for (row, snapshot) in
            result
                .iter_mut()
                .zip([&self.plan.before, &self.after[0], &self.after[1]])
        {
            for ((value, test), saved) in row.iter_mut().zip(TESTS).zip(snapshot) {
                let current = ring.statement(saved.version().address(), test)?;
                if current != *saved {
                    return None;
                }
                let Value::Count(n) = current.value() else {
                    return None;
                };
                *value = *n;
            }
        }
        Some(result)
    }
}

pub(super) fn check_revisions(predictions: Values) {
    let run = || Plan::file(predictions).observe([[2; 4]; 2]);
    let mut trial = run();
    let Plan { engine, owner, .. } = &trial.plan;
    let edits: Vec<_> = engine
        .history(owner)
        .unwrap()
        .iter()
        .filter_map(|event| {
            let Change::Edit { record, .. } = &event.change else {
                return None;
            };
            assert!(event.decision.is_ok());
            assert_eq!(event.tick, 0);
            Some(record.address.id.as_str())
        })
        .collect();
    assert_eq!(edits, ["paths", "first", "second"]);
    assert!(trial.review().is_some());
    trial
        .plan
        .engine
        .apply(&[&trial.plan.owner], Change::Advance(2))
        .unwrap();
    assert!(trial.review().is_none());

    for forecast in [true, false] {
        let mut trial = run();
        let plan = &mut trial.plan;
        let (writer, saved, values) = if forecast {
            (&plan.owner, &plan.before, predictions)
        } else {
            (&plan.instruments[0], &trial.after[0], [2; 4])
        };
        let version = saved[0].version();
        let replacement = record(version.address(), values);
        plan.engine
            .apply(&[writer], Change::replace(version.clone(), replacement))
            .unwrap();
        assert!(trial.review().is_none());
    }

    let mut trial = run();
    trial
        .plan
        .engine
        .apply(
            &[&trial.plan.owner],
            Change::Revoke(
                trial.plan.owner.name().into(),
                Right::Inspect(Address::new(READING, "second")),
            ),
        )
        .unwrap();
    assert!(trial.review().is_none());

    let mut trial = run();
    trial.after = run().after;
    assert!(trial.review().is_none());
}
