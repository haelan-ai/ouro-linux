// SPDX-License-Identifier: MPL-2.0

//! A controller reports a completed check against the source it actually
//! used. A reconciliation or a reread of the same check supplies no new
//! evidence. Both numbers are scoped to a continuous watch of the records.

use crate::{
    foundation::Comparison,
    schema::{self, Nature, Observed, Shape},
    yaml::Value,
};
use store::{Key, Phase, Read, Record, links, names, telemetry};

/// Decimal text preserves the full unsigned range of record versions.
/// Identity travels with the sample without independently signalling drift.
pub const REVISION: Observed = identity(
    telemetry::REVISION,
    "positive record version of the source configuration used when the check began",
);
pub const OBSERVATION: Observed = identity(
    telemetry::OBSERVATION,
    "positive sequence number of the completed check, increasing within the same source revision",
);

const fn identity(name: &'static str, description: &'static str) -> Observed {
    Observed {
        name,
        description,
        shape: Shape::Text,
        nature: Nature::Fact,
    }
    .compared(Comparison::Sample)
}

/// A condition can attest one of its own publisher's state fields.
pub fn input<'a>(condition: &str, input: &'a str) -> Option<(Key, &'a str)> {
    let (address, field) = input.rsplit_once('#')?;
    let key = links::key(address)?;
    let (namespace, _) = condition.split_once('/')?;
    if !names::is_type(&key.r#type)
        || names::versioned(&key.r#type)?.3 != Some("state")
        || names::namespace(&key.r#type) != key.namespace()
        || key.namespace() != namespace
        || field.is_empty()
        || !field
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return None;
    }
    Some((key, field))
}

/// The producer's explicit success value for the field named by a
/// condition. Display colors and healthy-looking field names have no role.
#[derive(Debug)]
pub struct Criterion {
    pub key: Key,
    field: String,
    shape: Value,
}

// Only a value the producer can publish can count against a repair.
// In particular, a second spelling of the same integer must not look
// like a different result when compared with the declared text.
fn reading(shape: &Value, value: &Value) -> Option<()> {
    let text = value.as_str()?;
    if text.trim().is_empty() || text == schema::MASK {
        return None;
    }
    schema::check_published(value, shape, "observation", &schema::FORMATS).ok()?;
    if shape.get("type")?.as_str()? == "integer" && text.parse::<i64>().ok()?.to_string() != text {
        return None;
    }
    Some(())
}

impl Criterion {
    /// The state schema published when the controller claims this collection.
    pub fn schema_key(key: &Key) -> Key {
        Key::new(
            key.namespace(),
            &format!("{}.schema", key.r#type),
            crate::ONLY,
        )
    }

    pub fn declared(key: Key, field: &str, schema: &Record) -> Option<Self> {
        if schema.phase != Phase::Active || schema.key != Self::schema_key(&key) {
            return None;
        }
        Self::from_schema(key, field, &schema.spec)
    }

    /// Use a watch's cached active declaration at `schema_key(&key)`.
    pub fn from_schema(key: Key, field: &str, schema: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(schema).ok()?;
        store::described::published(text).ok()?;
        let address = Self::schema_key(&key);
        telemetry::discover(address.namespace(), &address.r#type, &address.id, schema)
            .filter(|observation| observation.input)?;
        let shape = Read::declaration(schema)?;
        let Value::List(fields) = shape.get("fields")? else {
            return None;
        };
        let item = fields
            .iter()
            .find(|f| f.get("name").and_then(Value::as_str) == Some(field))?;
        reading(item, item.get(telemetry::CONFIRMS)?)?;
        Some(Self {
            key,
            field: field.to_owned(),
            shape: item.clone(),
        })
    }

    /// A completed check's sequence number and whether its value confirms
    /// the condition. Missing or invalid evidence has no outcome.
    pub fn outcome(&self, row: &Record, source: &str, revision: u64) -> Option<(u64, bool)> {
        if row.key != self.key || row.phase != Phase::Active || revision == 0 {
            return None;
        }
        let sample = Read::declaration(&row.spec)?;
        let text = |key| sample.get(key)?.as_str();
        if source.is_empty()
            || source == schema::MASK
            || text("source")? != source
            || text(REVISION.name)? != revision.to_string()
        {
            return None;
        }
        let observation = text(OBSERVATION.name)?;
        let n = observation.parse::<u64>().ok()?;
        if n == 0 || n.to_string() != observation {
            return None;
        }
        let result = sample.get(&self.field)?;
        reading(&self.shape, result)?;
        Some((n, result == self.shape.get(telemetry::CONFIRMS)?))
    }

    /// Read one successful completion. A configuration address by itself
    /// cannot tell which revision supplied a check already in flight.
    pub fn confirmation(&self, row: &Record, source: &str, revision: u64) -> Option<u64> {
        let (number, confirmed) = self.outcome(row, source, revision)?;
        confirmed.then_some(number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{Described, Mark};
    use store::described::{self, Kind};

    const STATE: Described = Described::new(
        "lab.Probe.v1.state",
        "a completed probe",
        &[
            OBSERVATION,
            REVISION,
            Observed {
                name: "result",
                description: "whether the probe passed",
                shape: Shape::Text,
                nature: Nature::Fact,
            },
            Observed {
                name: "count",
                description: "number of replies received",
                shape: Shape::Integer { min: 0, max: 1 },
                nature: Nature::Fact,
            },
            Observed {
                name: "valid",
                description: "whether the reply was valid",
                shape: Shape::Bool,
                nature: Nature::Fact,
            },
            Observed {
                name: "status",
                description: "the result code",
                shape: Shape::Choice(&["ok", "error"]),
                nature: Nature::Fact,
            },
        ],
    );

    fn record(key: Key, spec: &str) -> Record {
        Record {
            key,
            version: 1,
            spec: spec.as_bytes().to_vec(),
            phase: Phase::Active,
            finalizers: vec![],
        }
    }

    #[test]
    fn confirmation_is_explicit_and_does_not_make_sample_numbers_drift() {
        let key = Key::of("lab.Probe.v1.state", "blue");
        let schema = |mark| {
            let body = STATE.published(&[], &[("result", mark, "pass")]);
            record(
                Key::only("lab.Probe.v1.state.schema"),
                &format!("class: state\n{body}"),
            )
        };
        let row = schema(Mark::Confirms);
        let shape = Read::declaration(&row.spec).unwrap();
        assert_eq!(
            described::samples(&shape),
            ["observation".into(), "revision".into()].into()
        );
        assert!(Criterion::declared(key.clone(), "result", &schema(Mark::Good)).is_none());
        let mut excluded = row.clone();
        excluded.spec.extend_from_slice(b"\nreference: no\n");
        assert!(Criterion::declared(key.clone(), "result", &excluded).is_none());
        let check = Criterion::declared(key.clone(), "result", &row).unwrap();
        let source = "lab.Probe.v1.configuration/blue";
        let read = |body: &str| check.outcome(&record(key.clone(), body), source, 2);
        let good = format!("source: {source}\nresult: pass\nrevision: 2\nobservation: 9\n");
        let failed = good.replace("pass", "fail");
        assert_eq!(read(&good), Some((9, true)));
        assert_eq!(read(&failed), Some((9, false)));
        let confirm = |body: &str| check.confirmation(&record(key.clone(), body), source, 2);
        assert_eq!(confirm(&good), Some(9));
        assert_eq!(confirm(&failed), None);
        for invalid in [
            failed.replace("fail", schema::MASK),
            failed.replace("fail", ""),
            failed.replace("result: fail\n", ""),
            failed.replace("result: fail", "result:\n  - fail"),
            failed.replace("result: fail", "result:\n  status: error"),
            failed.replace("revision: 2", "revision: 1"),
            good.replace("/blue", "/green"),
            good.replace("revision: 2", "revision: 1"),
            good.replace("observation: 9", "observation: 0"),
            good.replace("observation: 9", "observation: 09"),
            good.replace("observation: 9", ""),
            format!("{good}result: pass\n"),
        ] {
            assert_eq!(read(&invalid), None, "{invalid}");
        }
        let mut stale = record(key.clone(), &failed);
        stale.phase = Phase::Deleting;
        assert_eq!(check.outcome(&stale, source, 2), None);
        stale.phase = Phase::Active;
        stale.key.id = "green".into();
        assert_eq!(check.outcome(&stale, source, 2), None);
        let mut withdrawn = row;
        withdrawn.phase = Phase::Deleting;
        assert!(Criterion::declared(key, "result", &withdrawn).is_none());
    }

    #[test]
    fn a_negative_result_must_fit_the_same_declaration_as_a_positive_one() {
        let key = Key::of("lab.Probe.v1.state", "blue");
        let source = "lab.Probe.v1.configuration/blue";
        for (field, pass, fail, invalid) in [
            ("count", "1", "0", ["-1", "2", "01", "zero"]),
            ("valid", "true", "false", ["True", "no", "0", "1"]),
            ("status", "ok", "error", ["unknown", "bad", "OK", "0"]),
        ] {
            let criterion = |expected| {
                let body = STATE.published(&[], &[(field, Mark::Confirms, expected)]);
                Criterion::from_schema(
                    key.clone(),
                    field,
                    format!("class: state\n{body}").as_bytes(),
                )
            };
            assert!(criterion(invalid[0]).is_none());
            let check = criterion(pass).unwrap();
            let outcome = |value: &str| {
                let body =
                    format!("source: {source}\n{field}: {value}\nrevision: 2\nobservation: 7\n");
                check.outcome(&record(key.clone(), &body), source, 2)
            };
            assert_eq!(outcome(pass), Some((7, true)));
            assert_eq!(outcome(fail), Some((7, false)));
            for value in invalid {
                assert_eq!(outcome(value), None, "{field}: {value}");
            }
        }
    }

    #[test]
    fn the_gate_requires_sample_identity_and_a_state_fact() {
        let spec = STATE.published(&[], &[("result", Mark::Confirms, "pass")]);
        described::check(&spec, Kind::State).unwrap();
        assert!(described::check(&spec, Kind::Config).is_err());
        for invalid in [
            spec.replace("name: observation", "name: missing"),
            spec.replace("name: revision", "name: missing"),
            spec.replace("compare: sample", "compare: change"),
            spec.replace("value: fact", "value: measurement"),
        ] {
            assert!(
                described::check(&invalid, Kind::State).is_err(),
                "{invalid}"
            );
        }
    }
}
