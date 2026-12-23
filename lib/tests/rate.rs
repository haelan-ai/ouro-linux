// SPDX-License-Identifier: MPL-2.0

mod common;

use common::{grant, start};
use ouro::{
    Address, Category, Change, Counter, CounterSample, Engine, Identity, Key, Record, Right,
    Schema, Value, library, standard,
};
use std::time::Duration;

const TYPE: &str = "garden.Delivery.v1.telemetry";

struct Meter {
    engine: Engine,
    owner: Identity,
    data: Address,
    unit: Key,
    schema: Address,
}

impl Meter {
    fn new() -> Self {
        Self::with_lifetime(None)
    }

    fn with_lifetime(ticks: Option<u64>) -> Self {
        Self::with_policy(ticks, Counter::default())
    }

    fn with_policy(ticks: Option<u64>, policy: Counter) -> Self {
        let (mut engine, owner) = start();
        let terms = library! { "garden" {
            drops(1): Category::Unit, "Drops delivered.", [standard::count()];
        }};
        let unit = terms[0].key.clone();
        grant(&mut engine, &owner, &owner, Right::Publish(unit.clone()));
        engine.apply(&[&owner], Change::Publish(terms)).unwrap();
        let declaration = Schema::new(TYPE, "Flow through a meter.")
            .counter_with("inlet", unit.clone(), policy)
            .counter("outlet", unit.clone())
            .measurement("gauge", standard::measurement(), unit.clone());
        let declaration = if let Some(limit) = ticks {
            declaration.fresh_for(limit).unwrap()
        } else {
            declaration
        };
        let data = Address::new(TYPE, "shared");
        let schema = declaration.address();
        for address in [unit.address(), data.clone(), schema.clone()] {
            for right in [Right::See(address.clone()), Right::Inspect(address)] {
                grant(&mut engine, &owner, &owner, right);
            }
        }
        grant(
            &mut engine,
            &owner,
            &owner,
            Right::Link(unit.address(), standard::count().address()),
        );
        for key in [
            standard::count(),
            standard::measurement(),
            standard::key("telemetry"),
            standard::key("sample"),
            unit.clone(),
        ] {
            grant(
                &mut engine,
                &owner,
                &owner,
                Right::Link(schema.clone(), key.address()),
            );
        }
        engine
            .apply(&[&owner], Change::Define(declaration))
            .unwrap();
        grant(&mut engine, &owner, &owner, Right::Operate(data.clone()));
        Self {
            engine,
            owner,
            data,
            unit,
            schema,
        }
    }

    fn observe(&mut self, time: u64, count: u64) -> CounterSample {
        let data = Record::new(self.data.clone())
            .with("inlet", Value::Count(count))
            .with("outlet", Value::Count(count))
            .with("gauge", Value::Count(count));
        self.engine
            .apply(&[&self.owner], Change::put(data))
            .unwrap();
        self.read("inlet", time).unwrap()
    }

    fn read(&self, name: &str, time: u64) -> Option<CounterSample> {
        self.engine
            .ring(&[&self.owner])
            .sample(&self.data, name, Duration::from_nanos(time))
    }
}

#[test]
fn an_event_unit_alone_never_promotes_a_gauge_to_a_counter() {
    let mut meter = Meter::new();
    let a = meter.observe(0, 10);
    assert_eq!(a.value(), 10);
    assert_eq!(a.unit(), &meter.unit);
    assert_eq!(a.rate_unit(), "drops/s");
    assert!(meter.read("gauge", 1).is_none());
    assert!(meter.read("unknown", 1).is_none());
    let b = meter.observe(2_000_000_000, 15);
    let span = [Some(a), Some(b)];
    assert_eq!(
        CounterSample::per_second(&span, Duration::from_secs(3)),
        Some(3)
    );
    assert_eq!(
        CounterSample::per_second(&span, Duration::from_secs(2)),
        None
    );
}

#[test]
fn no_window_can_mix_fields_or_engine_instances() {
    let mut meter = Meter::new();
    let first = meter.observe(0, 1);
    meter.observe(1_000_000_000, 5);
    let other = meter.read("outlet", 1_000_000_000).unwrap();
    let foreign = Meter::new().observe(1_000_000_000, 5);
    for last in [other, foreign] {
        assert_eq!(
            CounterSample::per_second(&[Some(first.clone()), Some(last)], Duration::from_secs(2)),
            None
        );
    }
}

#[test]
fn no_rate_is_better_than_a_plausible_rate_across_a_reset() {
    let mut meter = Meter::new();
    let a = meter.observe(0, 10);
    let reset = meter.observe(1_000_000_000, 1);
    let b = meter.observe(2_000_000_000, 14);
    let gap = Duration::from_secs(5);
    assert_eq!(CounterSample::per_second(&[], gap), None);
    assert_eq!(CounterSample::per_second(&[Some(a.clone())], gap), None);
    for middle in [Some(reset), None] {
        assert_eq!(
            CounterSample::per_second(&[Some(a.clone()), middle, Some(b.clone())], gap),
            None
        );
    }
    let huge = meter.observe(2_000_000_001, u64::MAX);
    assert_eq!(CounterSample::per_second(&[Some(b), Some(huge)], gap), None);
}

#[test]
fn withdrawing_any_link_or_read_in_the_interpretation_blocks_new_samples() {
    let mut meter = Meter::new();
    let saved = meter.observe(0, 123);
    for right in [
        Right::See(meter.data.clone()),
        Right::Inspect(meter.data.clone()),
        Right::See(meter.schema.clone()),
        Right::Inspect(meter.schema.clone()),
        Right::Link(meter.schema.clone(), meter.unit.address()),
        Right::Inspect(meter.unit.address()),
        Right::Link(meter.unit.address(), standard::count().address()),
        Right::Link(
            standard::count().address(),
            standard::measurement().address(),
        ),
        Right::See(standard::measurement().address()),
        Right::Inspect(standard::key("sample").address()),
    ] {
        let withdrawal = Change::Revoke(meter.owner.name().into(), right.clone());
        meter.engine.apply(&[&meter.owner], withdrawal).unwrap();
        assert!(meter.read("inlet", 1).is_none());
        assert_eq!(saved.value(), 123);
        grant(&mut meter.engine, &meter.owner, &meter.owner, right);
        assert!(meter.read("inlet", 1).is_some());
    }
}

#[test]
fn only_a_fresh_unchanged_report_establishes_zero_delivery() {
    let mut meter = Meter::new();
    let gap = Duration::from_secs(5);
    let first = meter.observe(0, 10);
    let repeated = meter.read("inlet", 1_000_000_000);
    assert_eq!(
        CounterSample::per_second(&[Some(first.clone()), repeated], gap),
        None
    );

    let fresh = meter.observe(1_000_000_000, 10);
    assert_eq!(
        CounterSample::per_second(&[Some(first), Some(fresh.clone())], gap),
        Some(0)
    );
    meter.observe(2_000_000_000, 2);
    let recovered = meter.observe(3_000_000_000, 15);
    assert_eq!(
        CounterSample::per_second(&[Some(fresh), Some(recovered.clone())], gap),
        None
    );

    let substitute = meter.engine.enroll(&meter.owner, "substitute").unwrap();
    grant(
        &mut meter.engine,
        &meter.owner,
        &substitute,
        Right::Operate(meter.data.clone()),
    );
    let report = Record::new(meter.data.clone())
        .with("inlet", Value::Count(15))
        .with("outlet", Value::Count(15))
        .with("gauge", Value::Count(15));
    meter
        .engine
        .apply(&[&substitute], Change::put(report))
        .unwrap();
    let alternate = meter.read("inlet", 4_000_000_000);
    assert_eq!(
        CounterSample::per_second(&[Some(recovered), alternate], gap),
        None
    );
}

#[test]
fn even_an_unobserved_gap_breaks_the_meter_series() {
    let mut meter = Meter::with_lifetime(Some(2));
    let first = meter.observe(0, 5);
    meter
        .engine
        .apply(&[&meter.owner], Change::Advance(2))
        .unwrap();
    // Nobody polled between these reports. The reader's own elapsed time
    // still fits the rate window. The Engine knows the first report expired.
    let next = meter.observe(1_000_000_000, 12);
    let third = meter.observe(2_000_000_000, 20);
    let gap = Duration::from_secs(5);
    assert_eq!(
        CounterSample::per_second(&[Some(first), Some(next.clone())], gap),
        None
    );
    assert_eq!(
        CounterSample::per_second(&[Some(next), Some(third)], gap),
        Some(8)
    );
    meter
        .engine
        .apply(&[&meter.owner], Change::Advance(4))
        .unwrap();
    assert!(meter.read("inlet", 3_000_000_000).is_none());
}

fn inlet() -> Counter {
    Counter {
        min: 1,
        max: 20,
        optional: true,
        sensitive: true,
        rate: Some("flow".into()),
    }
}

#[test]
fn a_missing_count_is_neither_zero_nor_a_writable_rate() {
    let mut m = Meter::with_policy(None, inlet());
    let base = Record::new(m.data.clone())
        .with("outlet", Value::Count(0))
        .with("gauge", Value::Count(3));
    let mut write = |r| m.engine.apply(&[&m.owner], Change::put(r));
    for n in [1, 20] {
        write(base.clone().with("inlet", Value::Count(n))).unwrap();
    }
    write(base.clone()).unwrap();
    for r in [
        base.clone().with("inlet", Value::Count(0)),
        base.clone().with("inlet", Value::Count(21)),
        base.clone().with("inlet", Value::Flag(true)),
        base.clone().with("flow", Value::Count(7)),
        base.with("unknown", Value::Count(7)),
        Record::new(m.data.clone()).with("gauge", Value::Count(3)),
    ] {
        assert_eq!(write(r).unwrap_err(), ouro::Refusal::InvalidRecord);
    }
    let view = m.engine.ring(&[&m.owner]).view();
    let Value::Counters(policies) = &view.get(&m.schema).unwrap().fields()["counters"] else {
        panic!("missing description")
    };
    assert_eq!(policies["inlet"], inlet());
    assert_eq!(policies["outlet"], Counter::default());
}

#[test]
fn a_statement_requires_both_revision_and_sensitive_field_access() {
    let mut m = Meter::with_policy(None, inlet());
    let report = Record::new(m.data.clone())
        .with("inlet", Value::Count(7))
        .with("outlet", Value::Count(2))
        .with("gauge", Value::Count(5));
    m.engine.apply(&[&m.owner], Change::put(report)).unwrap();
    let read = |m: &Meter, field: &str| m.engine.ring(&[&m.owner]).statement(&m.data, field);
    assert!(read(&m, "outlet").is_none());
    grant(
        &mut m.engine,
        &m.owner,
        &m.owner,
        Right::Track(m.data.clone()),
    );
    assert_eq!(read(&m, "outlet").unwrap().form(), ouro::Form::Observation);
    assert!(read(&m, "inlet").is_none());
    grant(
        &mut m.engine,
        &m.owner,
        &m.owner,
        Right::Sensitive(m.data.clone(), "inlet".into()),
    );
    assert_eq!(read(&m, "inlet").unwrap().value(), &Value::Count(7));
}

#[test]
fn past_samples_still_require_permission_to_inspect_a_sensitive_field() {
    let mut m = Meter::with_policy(None, inlet());
    grant(
        &mut m.engine,
        &m.owner,
        &m.owner,
        Right::History(m.data.clone()),
    );
    let data = Record::new(m.data.clone())
        .with("inlet", Value::Count(7))
        .with("outlet", Value::Count(2))
        .with("gauge", Value::Count(5));
    m.engine.apply(&[&m.owner], Change::put(data)).unwrap();
    let reading = |m: &Meter| {
        m.engine
            .ring(&[&m.owner])
            .navigation()
            .history(&m.data)
            .next()
            .unwrap()
            .reading
            .unwrap()
    };
    assert_eq!(reading(&m).fields()["outlet"], Value::Count(2));
    assert!(!reading(&m).fields().contains_key("inlet"));
    let sensitive = Right::Sensitive(m.data.clone(), "inlet".into());
    grant(&mut m.engine, &m.owner, &m.owner, sensitive.clone());
    assert_eq!(reading(&m).fields()["inlet"], Value::Count(7));
    m.engine
        .apply(
            &[&m.owner],
            Change::Revoke(m.owner.name().into(), sensitive),
        )
        .unwrap();
    assert!(!reading(&m).fields().contains_key("inlet"));
}

#[test]
fn hidden_count_changes_never_appear_in_a_watch_or_a_live_rate() {
    let mut m = Meter::with_policy(None, inlet());
    let observer = m.engine.enroll(&m.owner, "observer").unwrap();
    for right in [Right::See(m.data.clone()), Right::Inspect(m.data.clone())] {
        grant(&mut m.engine, &m.owner, &observer, right);
    }
    let sensitive = Right::Sensitive(m.data.clone(), "inlet".into());
    grant(&mut m.engine, &m.owner, &m.owner, sensitive.clone());
    let report = |m: &mut Meter, n| {
        let data = Record::new(m.data.clone())
            .with("inlet", Value::Count(n))
            .with("outlet", Value::Count(2))
            .with("gauge", Value::Count(5));
        m.engine.apply(&[&m.owner], Change::put(data)).unwrap();
    };
    report(&mut m, 3);
    let first = m.read("inlet", 0).unwrap();
    let mut watch = m.engine.ring(&[&observer]).watch().unwrap();
    report(&mut m, 7);
    assert!(watch.poll(&m.engine.ring(&[&observer])).unwrap().is_empty());
    let last = m.read("inlet", 1_000_000_000).unwrap();
    let window = [Some(first), Some(last)];
    let gap = Duration::from_secs(2);
    let flow = |m: &Meter| {
        m.engine
            .ring(&[&m.owner])
            .rate(&m.data, "flow", &window, gap)
    };
    assert_eq!(flow(&m), Some(4));
    m.engine
        .apply(
            &[&m.owner],
            Change::Revoke(m.owner.name().into(), sensitive.clone()),
        )
        .unwrap();
    let view = m.engine.ring(&[&m.owner]).view();
    let fields = view.get(&m.data).unwrap().fields();
    assert_eq!(fields["outlet"], Value::Count(2));
    assert!(!fields.contains_key("inlet"));
    assert!(m.read("inlet", 2_000_000_000).is_none());
    assert_eq!(flow(&m), None);
    // No withdrawal can erase information already disclosed to this reader.
    assert_eq!(CounterSample::per_second(&window, gap), Some(4));
    grant(&mut m.engine, &m.owner, &m.owner, sensitive);
    assert_eq!(flow(&m), Some(4));
    report(&mut m, 8);
    assert_eq!(flow(&m), None);
}

#[test]
fn a_name_cannot_substitute_another_field_or_meter_for_the_source() {
    let mut m = Meter::with_policy(
        None,
        Counter {
            rate: Some("flow".into()),
            ..Counter::default()
        },
    );
    let mut foreign = Meter::new();
    let gap = Duration::from_secs(2);
    let start = m.observe(0, 3);
    let other_start = m.read("outlet", 0);
    let end = m.observe(1_000_000_000, 7);
    let other_end = m.read("outlet", 1_000_000_000);
    let chain = [&m.owner];
    let ring = m.engine.ring(&chain);
    let pair = [Some(start), Some(end)];
    assert_eq!(ring.rate(&m.data, "flow", &pair, gap), Some(4));
    assert_eq!(ring.rate(&m.data, "inlet_per_second", &pair, gap), None);
    for wrong in [
        [other_start, other_end],
        [
            Some(foreign.observe(0, 3)),
            Some(foreign.observe(1_000_000_000, 7)),
        ],
    ] {
        assert_eq!(CounterSample::per_second(&wrong, gap), Some(4));
        assert_eq!(ring.rate(&m.data, "flow", &wrong, gap), None);
    }
}

#[test]
fn invalid_intervals_and_ambiguous_rate_names_fail_admission() {
    let mut m = Meter::new();
    let schema = || Schema::new("garden.Other.v1.telemetry", "Another meter.");
    let other = || Counter {
        rate: Some("flow".into()),
        ..Counter::default()
    };
    for declaration in [
        schema().counter_with(
            "a",
            m.unit.clone(),
            Counter {
                min: 3,
                max: 2,
                ..other()
            },
        ),
        schema().counter_with(
            "a",
            m.unit.clone(),
            Counter {
                rate: Some(String::new()),
                ..other()
            },
        ),
        schema().counter_with("flow", m.unit.clone(), other()),
        schema()
            .counter_with("a", m.unit.clone(), other())
            .field("flow", ouro::Shape::Text),
        schema()
            .field("flow", ouro::Shape::Text)
            .counter_with("a", m.unit.clone(), other()),
        schema()
            .counter_with("a", m.unit.clone(), other())
            .counter_with("b", m.unit.clone(), other()),
    ] {
        assert_eq!(
            m.engine
                .apply(&[&m.owner], Change::Define(declaration))
                .unwrap_err(),
            ouro::Refusal::InvalidDefinition
        );
    }
}
