// SPDX-License-Identifier: MPL-2.0

//! Start with independent Engines. The only information that needs to
//! survive is the checkpoint and the steward's choice of its fingerprint.
mod common;
use common::{grant, start};
use ouro::engine::recovery::Checkpoint;
use ouro::{
    Address, Cause, Change, Counter, Engine, Identity, Record, Refusal, Right, Schema, Shape,
    Value, Writer, standard,
};
use ouro::{Category, Key, library};
use std::io::Write;

const TRAY: &str = "garden.Inventory.v1.state";

fn tray(id: &str) -> Address {
    Address::new(TRAY, id)
}

fn counts() -> Schema {
    Schema::new(TRAY, "Count planted.")
        .field("seeds", Shape::Count)
        .exclusive()
        .persistent()
}

struct Garden {
    engine: Engine,
    steward: Identity,
    worker: Identity,
    writer: Writer,
}

impl Garden {
    fn new(schema: Schema) -> Self {
        let (engine, steward) = start();
        Self::declare(engine, steward, schema)
    }

    fn with_unit(schema: Schema) -> Self {
        Self::seeds(schema, "Seeds planted.")
    }
    fn seeds(schema: Schema, description: &str) -> Self {
        let (mut engine, steward) = start();
        let mut terms = library! { "garden" {
            seeds(1): Category::Unit, "Seeds planted.", [standard::count()];
        }};
        terms[0].description = description.to_owned();
        grant(
            &mut engine,
            &steward,
            &steward,
            Right::Publish(terms[0].key.clone()),
        );
        engine.apply(&[&steward], Change::Publish(terms)).unwrap();
        let unit = Key::new("garden", "seeds", 1);
        for right in [
            Right::See(unit.address()),
            Right::Inspect(unit.address()),
            Right::Link(unit.address(), standard::count().address()),
        ] {
            grant(&mut engine, &steward, &steward, right);
        }
        Self::declare(engine, steward, schema)
    }

    fn declare(mut engine: Engine, steward: Identity, schema: Schema) -> Self {
        engine.apply(&[&steward], Change::Define(schema)).unwrap();
        let worker = engine.enroll(&steward, "worker").unwrap();
        grant(&mut engine, &steward, &worker, Right::Claim(TRAY.into()));
        let writer = engine.claim(&worker, TRAY).unwrap();
        Self {
            engine,
            steward,
            worker,
            writer,
        }
    }

    fn allow(&mut self, id: &str) {
        grant(
            &mut self.engine,
            &self.steward,
            &self.worker,
            Right::Operate(tray(id)),
        );
    }

    fn follow(&mut self, id: &str) {
        for right in [
            Right::See(tray(id)),
            Right::Inspect(tray(id)),
            Right::Track(tray(id)),
        ] {
            grant(&mut self.engine, &self.steward, &self.worker, right);
        }
    }

    fn save(&self) -> Checkpoint {
        self.engine.checkpoint(&self.steward, TRAY).unwrap()
    }

    fn write(&mut self, id: &str, n: u64) {
        let record = Record::new(tray(id)).with("seeds", Value::Count(n));
        self.writer
            .apply(&mut self.engine, &[&self.worker], Change::put(record))
            .unwrap();
    }

    fn read(&self, id: &str) -> Option<Value> {
        self.engine
            .ring(&[&self.worker])
            .view()
            .get(&tray(id))?
            .fields()
            .get("seeds")
            .cloned()
    }

    fn recover(&mut self, cp: &Checkpoint) -> Result<(), Refusal> {
        self.engine.recover(
            &self.steward,
            &self.worker,
            &self.writer,
            cp.bytes(),
            cp.digest(),
        )
    }

    fn status(&self) -> ouro::Status {
        self.engine
            .ring(&[&self.worker])
            .status(&tray("a"))
            .unwrap()
    }
}

fn first() -> Garden {
    let mut g = Garden::new(counts());
    g.allow("a");
    g.follow("a");
    g.write("a", 12);
    g
}

#[test]
fn a_restored_value_leads_to_the_recovery_that_installed_it() {
    let saved = first().save();
    let mut now = Garden::new(counts());
    now.allow("a");
    now.follow("a");
    now.recover(&saved).unwrap();
    grant(
        &mut now.engine,
        &now.steward,
        &now.worker,
        Right::History(tray("a")),
    );
    let chain = [&now.worker];
    let nav = now.engine.ring(&chain).navigation();
    let entry = nav.why(&tray("a")).unwrap();
    assert_eq!(entry.action, ouro::client::navigation::Action::Recover);
    assert!(entry.reading.is_none());
    assert_eq!(
        nav.get(&tray("a")).unwrap().fields()["seeds"],
        Value::Count(12)
    );
    assert_eq!(nav.history(&tray("a")).count(), 1);
}

#[test]
fn a_saved_collection_crosses_a_file_boundary_but_a_grant_cannot() {
    let old = first();
    let mut watch = old.engine.ring(&[&old.worker]).watch().unwrap();
    assert_eq!(old.read("a"), Some(Value::Count(12)));
    assert!(matches!(
        old.engine.checkpoint(&old.worker, TRAY),
        Err(Refusal::Denied)
    ));
    let saved = old.save();
    let expected = saved.digest();
    let path = std::env::temp_dir().join(format!("ouro-inventory-{}.bin", std::process::id()));
    let mut file = std::fs::File::create_new(&path).unwrap();
    file.write_all(saved.bytes()).unwrap();
    file.sync_all().unwrap();
    drop((file, saved, old.engine));
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(path).unwrap();

    let mut now = Garden::new(counts());
    now.allow("a");
    let mut current = now.engine.ring(&[&now.worker]).watch().unwrap();
    for (owner, actor, handle) in [
        (&old.steward, &now.worker, &now.writer),
        (&now.steward, &old.worker, &now.writer),
        (&now.steward, &now.worker, &old.writer),
        (&now.worker, &now.worker, &now.writer),
    ] {
        assert_eq!(
            now.engine.recover(owner, actor, handle, &bytes, expected),
            Err(Refusal::Denied)
        );
    }
    now.engine
        .recover(&now.steward, &now.worker, &now.writer, &bytes, expected)
        .unwrap();
    let event = now
        .engine
        .history(&now.steward)
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(event.claim.as_ref(), Some(now.writer.claim()));
    assert_eq!(
        event.cause,
        Cause::Call(vec![Some(now.steward.name().into()), Some("worker".into())])
    );
    assert_eq!(event.decision, Ok(()));
    // A journal entry by itself carries no authority to repeat recovery.
    assert_eq!(
        now.writer
            .apply(&mut now.engine, &[&now.worker], event.change),
        Err(Refusal::Denied)
    );
    assert_eq!(
        watch.poll(&now.engine.ring(&[&now.worker])),
        Err(Refusal::Denied)
    );
    assert!(
        current
            .poll(&now.engine.ring(&[&now.worker]))
            .unwrap()
            .is_empty()
    );
    assert_eq!(now.read("a"), None);
    now.follow("a");
    assert_eq!(now.read("a"), Some(Value::Count(12)));
    assert!(now.status().recovered);
    assert_eq!(now.save().bytes(), bytes);
    assert_eq!(
        current
            .poll(&now.engine.ring(&[&now.worker]))
            .unwrap()
            .len(),
        1
    );
    now.write("a", 11);
    assert!(!now.status().recovered);
}

#[test]
fn an_invalid_tail_leaves_no_prefix_and_a_failed_attempt_does_not_choose_the_head() {
    let mut old = first();
    old.allow("b");
    old.write("b", 8);
    let cp = old.save();
    let mut g = Garden::new(counts());
    g.allow("a");
    g.follow("a");
    g.follow("b");
    assert!(g.recover(&cp).is_err());
    assert_eq!((g.read("a"), g.read("b")), (None, None));
    g.allow("b");
    g.write("a", 9);
    g.recover(&cp).unwrap();
    let before = g.status().version;
    g.recover(&cp).unwrap();
    assert_eq!(g.status().version, before);
    assert_eq!(
        (g.read("a"), g.read("b")),
        (Some(Value::Count(9)), Some(Value::Count(8)))
    );
}

#[test]
fn neither_replay_nor_a_different_head_can_fill_an_intentional_gap() {
    let mut g = first();
    let cp = g.save();
    for right in [Right::Remove(tray("a")), Right::Finalize(tray("a"))] {
        grant(&mut g.engine, &g.steward, &g.worker, right);
    }
    let v = g.status().version;
    g.engine.apply(&[&g.worker], Change::Hold(v)).unwrap();
    assert!(matches!(
        g.engine.checkpoint(&g.steward, TRAY),
        Err(Refusal::Pending)
    ));
    let v = g.status().version;
    g.writer
        .apply(&mut g.engine, &[&g.worker], Change::Withdraw(v))
        .unwrap();
    assert!(matches!(
        g.engine.checkpoint(&g.steward, TRAY),
        Err(Refusal::Pending)
    ));
    let v = g.status().version;
    g.engine.apply(&[&g.worker], Change::Finish(v)).unwrap();
    let withdrawn = g.save();
    let v = g.status().version;
    g.writer
        .apply(&mut g.engine, &[&g.worker], Change::Remove(v))
        .unwrap();
    assert_eq!(g.save().bytes(), withdrawn.bytes());
    g.recover(&cp).unwrap();
    assert!(g.engine.ring(&[&g.worker]).status(&tray("a")).is_none());
    let mut fresh = Garden::new(counts());
    fresh.allow("a");
    fresh.follow("a");
    fresh.recover(&withdrawn).unwrap();
    assert_eq!(fresh.recover(&cp), Err(Refusal::Conflict));
    assert_eq!(fresh.read("a"), None);
}

#[test]
fn integrity_and_compatibility_are_independent() {
    let cp = first().save();
    let mut g = Garden::new(counts());
    g.allow("a");
    g.follow("a");
    let mut altered = cp.bytes().to_vec();
    *altered.last_mut().unwrap() ^= 1;
    assert_eq!(
        g.engine
            .recover(&g.steward, &g.worker, &g.writer, &altered, cp.digest()),
        Err(Refusal::Conflict)
    );
    assert_eq!(g.read("a"), None);
    let mut changed = Garden::new(
        Schema::new(TRAY, "Count remaining.")
            .field("seeds", Shape::Count)
            .exclusive()
            .persistent(),
    );
    changed.allow("a");
    assert!(changed.recover(&cp).is_err());
    g.recover(&cp).unwrap();
    assert_eq!(g.read("a"), Some(Value::Count(12)));
}

#[test]
fn opting_in_cannot_renew_a_deadline_or_turn_a_request_into_a_report() {
    for schema in [
        counts().fresh_for(5).unwrap(),
        Schema::new(TRAY, "Unowned.")
            .field("seeds", Shape::Count)
            .persistent(),
        Schema::new("garden.Valve.v1.configuration", "Desired.")
            .field("open", Shape::Flag)
            .exclusive()
            .persistent(),
    ] {
        let (mut engine, steward) = start();
        assert!(engine.apply(&[&steward], Change::Define(schema)).is_err());
    }
    let mut g = Garden::new(
        Schema::new(TRAY, "Count planted.")
            .field("seeds", Shape::Count)
            .exclusive(),
    );
    g.allow("a");
    assert!(g.engine.checkpoint(&g.steward, TRAY).is_err());
    assert!(g.recover(&first().save()).is_err());
}

#[test]
fn a_private_counter_stays_private_and_a_restored_value_is_not_a_sample() {
    let schema = |sensitive| {
        Schema::new(TRAY, "Count planted.")
            .counter_with(
                "seeds",
                Key::new("garden", "seeds", 1),
                Counter {
                    sensitive,
                    ..Default::default()
                },
            )
            .exclusive()
            .persistent()
    };
    let mut old = Garden::with_unit(schema(false));
    old.allow("a");
    old.write("a", 2);
    let mut changed = Garden::seeds(schema(false), "Bags of seeds planted.");
    changed.allow("a");
    assert!(changed.recover(&old.save()).is_err());
    let mut private = Garden::with_unit(schema(true));
    private.allow("a");
    private.follow("a");
    private.recover(&old.save()).unwrap();
    assert_eq!(private.read("a"), None);
    grant(
        &mut private.engine,
        &private.steward,
        &private.worker,
        Right::Sensitive(tray("a"), "seeds".into()),
    );
    assert_eq!(private.read("a"), Some(Value::Count(2)));
    let mut public = Garden::with_unit(schema(false));
    public.allow("a");
    assert!(public.recover(&private.save()).is_err());
    let description = schema(true).address();
    for right in [
        Right::See(tray("a")),
        Right::Inspect(tray("a")),
        Right::Sensitive(tray("a"), "seeds".into()),
        Right::See(description.clone()),
        Right::Inspect(description.clone()),
    ] {
        grant(
            &mut private.engine,
            &private.steward,
            &private.steward,
            right,
        );
    }
    for key in [
        Key::new("garden", "seeds", 1),
        standard::count(),
        standard::measurement(),
        standard::key("state"),
        standard::key("sample"),
    ] {
        grant(
            &mut private.engine,
            &private.steward,
            &private.steward,
            Right::Link(description.clone(), key.address()),
        );
    }
    let sample = |garden: &Garden| {
        garden.engine.ring(&[&garden.steward]).sample(
            &tray("a"),
            "seeds",
            std::time::Duration::from_secs(1),
        )
    };
    assert!(sample(&private).is_none());
    private.write("a", 3);
    assert!(sample(&private).is_some());
}

#[test]
fn restoring_a_versioned_report_needs_tracking_and_a_current_claim() {
    let mut old = Garden::new(counts().versioned());
    old.allow("a");
    old.follow("a");
    let value = Record::new(tray("a")).with("seeds", Value::Count(6));
    old.writer
        .apply(&mut old.engine, &[&old.worker], Change::create(value))
        .unwrap();
    let saved = old.save();
    let mut fresh = Garden::new(counts().versioned());
    fresh.allow("a");
    assert_eq!(fresh.recover(&saved), Err(Refusal::Denied));
    fresh.follow("a");
    fresh
        .writer
        .relinquish(&mut fresh.engine, &fresh.worker)
        .unwrap();
    let next = fresh.engine.claim(&fresh.worker, TRAY).unwrap();
    assert_eq!(fresh.recover(&saved), Err(Refusal::Denied));
    fresh.writer = next;
    fresh.recover(&saved).unwrap();
    assert_eq!(fresh.read("a"), Some(Value::Count(6)));
    assert_ne!(old.status().version, fresh.status().version);
}
