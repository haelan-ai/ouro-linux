// SPDX-License-Identifier: MPL-2.0

//! A writer supplies observations. An investigator files each set of
//! hypotheses before the next observation. Both use ordinary grants.

use super::{ALL, NAME, PROGRAM, Sample, TRANSPORT, discover, rules};
use crate::{ABC, grant};
use ouro::{
    Address, Change, Engine, Form, Identity, Record, Right, Schema, Shape, Value, VerifiedImage,
    standard,
};

const LOOKUP: &str = "lab.Lookup.v1.state";
const GUESS: &str = "lab.Explanation.v1.state";
const FEATURES: [(&str, u8); 3] = [
    ("application", PROGRAM),
    ("tcp", TRANSPORT),
    ("second", NAME),
];

fn observed(engine: &Engine, agent: &Identity) -> Vec<Sample> {
    let chain = [agent];
    let ring = engine.ring(&chain);
    let mut history = Vec::new();
    for record in ring.view().records() {
        let key = record.address();
        if key.type_name != LOOKUP {
            continue;
        }
        let flag = |field| {
            let s = ring.statement(key, field)?;
            assert_eq!(s.form(), Form::Observation);
            let Value::Flag(value) = s.value() else {
                return None;
            };
            Some(*value)
        };
        let context = FEATURES.iter().try_fold(0, |bits, &(field, bit)| {
            flag(field).map(|yes| if yes { bits | bit } else { bits })
        });
        if let (Some(context), Some(result)) = (context, flag("success")) {
            history.push(Sample { context, result });
        }
    }
    history
}

fn explain(engine: &Engine, agent: &Identity) -> String {
    let history = observed(engine, agent);
    rules(&history, &discover(&history, ALL))
}

pub(super) fn exercise() {
    let (mut engine, owner) =
        Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
    let agent = engine.enroll(&owner, "investigator").unwrap();
    let meter = engine.enroll(&owner, "instrument").unwrap();
    crate::grant_statement_terms(
        &mut engine,
        &owner,
        &agent,
        &[Form::Hypothesis, Form::Observation],
    );
    let mut lookup = Schema::new(LOOKUP, "One conclusive lookup through the fixed gateway.")
        .statement("success", Shape::Flag, Form::Observation);
    for (field, _) in FEATURES {
        lookup = lookup.statement(field, Shape::Flag, Form::Observation);
    }
    let guess = Schema::new(GUESS, "Candidate fields and their predicted outcomes.").statement(
        "rules",
        Shape::Text,
        Form::Hypothesis,
    );
    for (schema, form) in [(lookup, "observation"), (guess, "hypothesis")] {
        let layout = schema.address();
        engine
            .apply(&[&owner], Change::Define(schema.versioned()))
            .unwrap();
        for right in [Right::See(layout.clone()), Right::Inspect(layout.clone())] {
            grant(&mut engine, &owner, &agent, right);
        }
        for name in ["state", form, "change"] {
            grant(
                &mut engine,
                &owner,
                &agent,
                Right::Link(layout.clone(), standard::key(name).address()),
            );
        }
    }

    // The answer key belongs to the harness. The learner receives only
    // the current Ring view. The record identifiers never enter its keys.
    let trials = [
        (0, true, "0=????????"),
        (PROGRAM | TRANSPORT, false, "0=YYYYYYYY"),
        (PROGRAM, true, "1=YNYNYNYN,2=YYNNYYNN"),
        (TRANSPORT, true, "2=YYNNYYNN"),
        (ALL, true, "3=YYYNYYYN"),
    ];
    for (i, (context, success, expected)) in trials.into_iter().enumerate() {
        let forecast = Address::new(GUESS, &i.to_string());
        let reading = Address::new(LOOKUP, &i.to_string());
        for (key, writer) in [(&forecast, &agent), (&reading, &meter)] {
            for right in [
                Right::See(key.clone()),
                Right::Track(key.clone()),
                Right::Operate(key.clone()),
            ] {
                grant(&mut engine, &owner, writer, right);
            }
            grant(&mut engine, &owner, &agent, Right::Inspect(key.clone()));
        }
        for right in [Right::See(reading.clone()), Right::Track(reading.clone())] {
            grant(&mut engine, &owner, &agent, right);
        }
        let prediction = explain(&engine, &agent);
        assert_eq!(prediction, expected);
        let filed = Record::new(forecast.clone()).with("rules", Value::Text(prediction));
        engine.apply(&[&agent], Change::create(filed)).unwrap();
        let before = engine
            .ring(&[&agent])
            .statement(&forecast, "rules")
            .unwrap();
        assert_eq!(before.form(), Form::Hypothesis);

        let mut record = Record::new(reading).with("success", Value::Flag(success));
        for (field, bit) in FEATURES {
            record = record.with(field, Value::Flag(context & bit != 0));
        }
        engine.apply(&[&meter], Change::create(record)).unwrap();
        assert_eq!(
            engine.ring(&[&agent]).statement(&forecast, "rules"),
            Some(before)
        );
    }

    assert_eq!(explain(&engine, &agent), "7=YYYN???Y");
    // Losing access to the fifth result reopens its alternatives.
    engine
        .apply(
            &[&owner],
            Change::Revoke(
                agent.name().into(),
                Right::Inspect(Address::new(LOOKUP, "4")),
            ),
        )
        .unwrap();
    assert_eq!(explain(&engine, &agent), "3=YYYNYYYN");
}
