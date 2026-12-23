// SPDX-License-Identifier: MPL-2.0

//! Exercise the same subscription, claims and field masks used by socket readers.
use super::*;
use crate::request::Reservation;
use crate::{Event, Store, WATCH_QUEUE};
use protocol::request::{Reply, Stage};
use std::sync::mpsc::{Receiver, TryRecvError};

mod navigation;
mod search;

const LIGHT: &str = "garden.Light.v1.state";
const SOIL: &str = "private.Soil.v1.state/bed";
const PUBLIC: &str = "description: A light report.\nfields:\n  - name: note\n    type: text\n    description: A note from the gardener.\n";
const PRIVATE: &str = "    sensitive: true\n";

fn service() -> Service {
    Service {
        node: Node::default(),
        store: Arc::new(Store::new()),
        writers: Arc::default(),
    }
}

fn grant(permissions: &[&str]) -> Grant {
    Grant {
        permissions: permissions.iter().map(|s| (*s).into()).collect(),
        ..Grant::default()
    }
}

fn watch(s: &Service, held: Grant, c: Option<Collection>) -> Receiver<Event> {
    s.store.subscribe(c, Some(s.subscription(Some(held))))
}

fn light() -> Key {
    Key::of(LIGHT, "bed")
}

fn inspection(s: &mut Service, private_phase: bool) -> (Writer, Key, Key) {
    let request = Key::of("garden.Vent.v1.check", "bed");
    let result = Key::of("garden.Inspection.v1.result", "bed");
    s.node.writers = Some(
        [&request, &result]
            .map(|key| ((key.namespace().to_owned(), key.r#type.clone()), 42))
            .into(),
    );
    s.node.judges = [("garden".into(), 43)].into();
    let writer = s.store.writer();
    s.store
        .claim_intent(
            writer,
            &[request.collection()],
            Some(std::time::Duration::from_secs(60)),
            &format!("description: Check the vent.\nresult: {}\n", result.r#type),
        )
        .unwrap();
    let schema = concat!(
        "description: A vent inspection.\ntype: map\nfields:\n",
        "  - name: note\n    type: text\n    description: A private note.\n    sensitive: true\n",
        "  - name: phase\n    type: text\n    description: Progress of the inspection.\n"
    );
    let mask = if private_phase { PRIVATE } else { "" };
    s.store
        .claim_described(writer, &[result.collection()], &format!("{schema}{mask}"))
        .unwrap();
    (writer, request, result)
}

#[test]
fn an_outcome_requires_both_reads_and_carries_only_the_projected_report() {
    let mut s = service();
    let (writer, request, result) = inspection(&mut s, false);
    let owner = Grant {
        who: Some(42),
        ..Grant::default()
    };
    let unissued = Reservation {
        request: request.clone(),
        result: result.clone(),
        engine: [1; 16],
        admission: [2; 16],
    };
    assert_eq!(s.read_outcome(Some(&owner), "gardener", &unissued), None);
    let (_, receipt) = s.store.ask_reserved(request.clone(), vec![]).unwrap();
    let follow = |held: &Grant| s.read_outcome(Some(held), "gardener", &receipt);
    assert_eq!(follow(&owner), Some((Stage::Waiting, None)));
    assert_eq!(s.read_report(Some(&owner), "gardener", &receipt), None);
    let other = Reservation {
        result: Key::new("garden", &result.r#type, "other"),
        ..receipt.clone()
    };
    assert_eq!(s.read_outcome(Some(&owner), "gardener", &other), None);
    s.store
        .create(
            writer,
            result.clone(),
            format!("phase: running\nnote: private\nsource: {SOIL}\n").into_bytes(),
        )
        .unwrap();
    // Asking for an inspection and reading its report do not grant a
    // read of the request. The ordinary report remains available.
    let caller = grant(&["x:garden.Vent", "r:garden.Inspection"]);
    assert_eq!(follow(&caller), None);
    let audit = s.store.list(&Collection::of(crate::audit::REFUSAL));
    assert_eq!(audit.len(), 1);
    assert_eq!(
        crate::Read::of(&audit[0].spec).get("type"),
        Some(request.r#type.as_str())
    );
    let report = s
        .read_one(Some(&caller), "gardener", result.clone(), None)
        .unwrap()
        .unwrap();
    let shown = crate::Read::of(&report.spec);
    assert_eq!(shown.get("note"), Some(crate::sensitive::MASK));
    assert_eq!(shown.get("source"), None);
    assert_eq!(
        s.read_report(Some(&caller), "gardener", &receipt),
        Some(report.clone())
    );
    assert_eq!(s.read_report(Some(&caller), "gardener", &other), None);
    let execute_only = grant(&["x:garden.Vent"]);
    assert_eq!(
        s.read_report(Some(&execute_only), "gardener", &receipt),
        None
    );
    assert_eq!(
        follow(&owner),
        Some((Stage::Reported(Reply::Running), Some(report)))
    );

    // The judge can inspect the request. It needs an independent grant
    // to read the inspection, and a delegate cannot borrow the owner's.
    let mut judge = Grant {
        who: Some(43),
        ..Grant::default()
    };
    assert_eq!(follow(&judge), None);
    judge.permissions.push("r:garden.Inspection".into());
    assert_eq!(follow(&judge), follow(&owner));
    let mut delegate = owner.clone();
    delegate.limits.push(caller.permissions);
    assert_eq!(follow(&delegate), None);
}

#[test]
fn a_private_phase_cannot_be_recovered_from_the_stage() {
    let mut s = service();
    let (writer, request, result) = inspection(&mut s, true);
    let (_, receipt) = s.store.ask_reserved(request.clone(), vec![]).unwrap();
    s.store
        .create(writer, result.clone(), b"phase: done\n".to_vec())
        .unwrap();
    assert_eq!(s.store.response(&request).unwrap().unwrap().0, Reply::Done);
    assert_eq!(s.read_outcome(None, "gardener", &receipt), None);
    assert_eq!(s.read_report(None, "gardener", &receipt), None);
}

#[test]
fn a_replacement_writer_cannot_answer_an_earlier_inspection() {
    let mut s = service();
    let (writer, request, result) = inspection(&mut s, false);
    let (_, receipt) = s.store.ask_reserved(request.clone(), vec![]).unwrap();
    s.store
        .create(writer, result.clone(), b"phase: running\n".to_vec())
        .unwrap();
    s.store.release(writer);
    let (next, _, _) = inspection(&mut s, false);
    s.store
        .create(next, result.clone(), b"phase: done\n".to_vec())
        .unwrap();
    let follow = || s.read_outcome(None, "gardener", &receipt);
    assert_eq!(follow(), Some((Stage::Closed, None)));
    assert_eq!(s.read_report(None, "gardener", &receipt), None);
    s.store.expire(Some(&request));
    assert_eq!(follow(), None);
    assert_eq!(s.read_report(None, "gardener", &receipt), None);
    assert!(s.store.get(&result).is_some());
}

#[test]
fn identical_keys_and_answers_do_not_continue_an_old_admission() {
    fn accept(s: &Service, writer: Writer, request: &Key) -> Reservation {
        let (_, receipt) = s.store.ask_reserved(request.clone(), vec![]).unwrap();
        s.store
            .create(writer, receipt.result.clone(), b"phase: done\n".to_vec())
            .unwrap();
        receipt
    }

    let mut s = service();
    let (writer, request, _) = inspection(&mut s, false);
    let first = accept(&s, writer, &request);
    s.store.withdraw(&first);
    let next = accept(&s, writer, &request);
    assert_eq!(first.engine, next.engine);
    assert_ne!(first.admission, next.admission);

    let mut other = service();
    let (writer, _, _) = inspection(&mut other, false);
    let foreign = accept(&other, writer, &request);
    assert_eq!(next.request, foreign.request);
    assert_eq!(next.result, foreign.result);
    assert_ne!(next.engine, foreign.engine);

    // Check the engine independently, even supposing a collision in
    // admission IDs. A stale timer must not remove the current request.
    let swapped = Reservation {
        engine: foreign.engine,
        ..next.clone()
    };
    for stale in [&first, &foreign, &swapped] {
        assert_eq!(s.read_outcome(None, "gardener", stale), None);
        assert_eq!(s.read_report(None, "gardener", stale), None);
        assert!(s.store.response_to(stale).is_err());
        s.store.withdraw(stale);
    }
    let report = s.read_report(None, "gardener", &next).unwrap();
    assert_eq!(
        s.read_outcome(None, "gardener", &next),
        Some((Stage::Reported(Reply::Done), Some(report)))
    );
    assert_eq!(s.store.response_to(&next).unwrap().unwrap().0, Reply::Done);
    assert_eq!(other.read_report(None, "gardener", &next), None);
}

#[test]
fn a_reservation_needs_both_complete_identities_on_the_wire() {
    let mut s = service();
    let (_, request, _) = inspection(&mut s, false);
    let (_, receipt) = s.store.ask_reserved(request, vec![]).unwrap();
    let wire = crate::api::store::Reservation::from(receipt.clone());
    assert_eq!(wire.clone().candidate().unwrap(), Some(receipt));
    for length in [0, 15, 16, 17] {
        let mut wrong = wire.clone();
        wrong.engine = vec![0; length];
        assert_eq!(wrong.candidate().unwrap(), None);
        let mut wrong = wire.clone();
        wrong.admission = vec![0; length];
        assert_eq!(wrong.candidate().unwrap(), None);
    }
}

#[test]
fn a_live_receipt_cannot_restore_a_delegates_replaced_grant() {
    use crate::server::{GRANT, ON_BEHALF};

    let mut s = service();
    let (writer, request, result) = inspection(&mut s, false);
    let (_, receipt) = s.store.ask_reserved(request, vec![]).unwrap();
    s.store
        .create(writer, result, b"phase: done\n".to_vec())
        .unwrap();

    let voucher = Key::of(GRANT, "inspection");
    let issuer = s.store.writer();
    s.store
        .claim_described(issuer, &[voucher.collection()], "description: A grant.\n")
        .unwrap();
    let issued = s
        .store
        .create(
            issuer,
            voucher.clone(),
            b"requester: gardener\npermissions: r:garden.Inspection\n".to_vec(),
        )
        .unwrap();
    let mut request = tonic::Request::new(());
    request
        .metadata_mut()
        .insert(ON_BEHALF, "grant:inspection".parse().unwrap());
    let mut held = grant(&["r:garden.Inspection"]);
    held.evidence = Evidence::capture(&s.store.state(), &request).unwrap();
    let report = || s.read_report(Some(&held), "gardener", &receipt);
    assert!(report().is_some());
    s.store
        .update(
            issuer,
            &voucher,
            issued.version,
            b"requester: someone-else\npermissions: all\n".to_vec(),
        )
        .unwrap();
    assert_eq!(report(), None);
    assert!(s.read_report(None, "gardener", &receipt).is_some());
}

#[test]
fn the_deadline_closes_the_result_before_the_next_cleanup() {
    let mut s = service();
    let (writer, request, result) = inspection(&mut s, false);
    let (_, receipt) = s.store.ask_reserved(request.clone(), vec![]).unwrap();
    s.store
        .create(writer, result.clone(), b"phase: running\n".to_vec())
        .unwrap();
    assert!(s.read_report(None, "gardener", &receipt).is_some());
    s.store.state().asked.get_mut(&request).unwrap().until = std::time::Instant::now();
    assert!(s.store.get(&result).is_some());
    assert_eq!(s.read_report(None, "gardener", &receipt), None);
    assert_eq!(
        s.read_outcome(None, "gardener", &receipt),
        Some((Stage::Expired, None))
    );
}

#[test]
fn the_queue_keeps_the_mask_from_the_time_of_publication() {
    let s = service();
    let db = &s.store;
    let w = db.writer();
    let key = light();
    let c = key.collection();
    db.claim_described(w, std::slice::from_ref(&c), &format!("{PUBLIC}{PRIVATE}"))
        .unwrap();
    let held = grant(&["r:garden.Light"]);
    let stream = watch(&s, held.clone(), Some(c.clone()));
    let first = db
        .create(w, key.clone(), b"note: short\n".to_vec())
        .unwrap();
    let second = db
        .update(
            w,
            &key,
            first.version,
            b"note: substantially-longer\n".to_vec(),
        )
        .unwrap();
    let get = |held: &Grant, writer| {
        s.read_one(Some(held), "gardener", key.clone(), writer)
            .unwrap()
            .unwrap()
    };
    let masked = get(&held, None);
    assert_eq!(get(&held, Some(w)), second);
    let mut delegated = held.clone();
    delegated.limits.push(held.permissions.clone());
    assert_eq!(get(&delegated, Some(w)), masked);
    assert_eq!(
        s.read_list(Some(&held), "gardener", &c, None).unwrap(),
        std::slice::from_ref(&masked)
    );
    let counts = s.catalog(Some(&held), None).counts();
    assert!(counts.contains(&(c.clone(), 1, masked.spec.len() as u64)));
    assert!(String::from_utf8_lossy(&masked.spec).contains(crate::sensitive::MASK));
    // Drain only after the schema and writer have disappeared.
    db.release(w);
    assert!(matches!(stream.try_recv(), Ok(Event::Snapshot(rows)) if rows.is_empty()));
    assert!(
        matches!(stream.try_recv(), Ok(Event::Created(r)) if r.spec == masked.spec && r.version == first.version)
    );
    assert!(matches!(stream.try_recv(), Ok(Event::Updated(r)) if r == masked));
    assert!(matches!(stream.try_recv(), Ok(Event::Deleted(r)) if r.spec == masked.spec));
}

#[test]
fn a_clearance_cannot_reveal_a_hidden_condition_or_source() {
    let s = service();
    let db = &s.store;
    let w = db.writer();
    db.claim_described(
        w,
        &[Collection::in_namespace("garden")],
        "description: A garden.\n",
    )
    .unwrap();
    db.describe(
        w,
        "garden",
        "A garden.",
        &[("bright".into(), "The bed has light.".into())],
    )
    .unwrap();
    let hidden = watch(&s, Grant::default(), None);
    let held = grant(&["r:garden.Condition"]);
    db.set_condition_from(w, "garden", "bright", true, "sun", &[SOIL.into()])
        .unwrap();
    let visible = watch(&s, held.clone(), None);
    let reports = s.reader(&mut db.state(), Some(&held)).conditions(None);
    assert_eq!(reports.len(), 1);
    assert!(reports[0].source.is_empty());
    db.release(w);
    assert!(matches!(hidden.try_recv(), Ok(Event::Snapshot(rows)) if rows.is_empty()));
    assert!(matches!(hidden.try_recv(), Err(TryRecvError::Empty)));
    assert!(matches!(visible.try_recv(), Ok(Event::Snapshot(_))));
    assert!(matches!(visible.try_recv(), Ok(Event::Condition(c)) if c == reports[0]));
    assert!(matches!(visible.try_recv(), Ok(Event::Cleared(c)) if c == reports[0]));
}

#[test]
fn activity_outside_the_view_cannot_disconnect_a_slow_reader() {
    let s = service();
    let db = &s.store;
    let w = db.writer();
    let key = Key::of("private.Soil.v1.state", "bed");
    db.claim_described(w, &[light().collection(), key.collection()], PUBLIC)
        .unwrap();
    let stream = watch(&s, grant(&["r:garden.Light"]), None);
    let mut row = db
        .create(w, key.clone(), b"note: start\n".to_vec())
        .unwrap();
    for i in 0..=WATCH_QUEUE {
        row = db
            .update(
                w,
                &key,
                row.version,
                format!("note: change-{i}\n").into_bytes(),
            )
            .unwrap();
    }
    let visible = db.create(w, light(), b"note: visible\n".to_vec()).unwrap();
    assert!(matches!(stream.try_recv(), Ok(Event::Snapshot(_))));
    assert!(matches!(stream.try_recv(), Ok(Event::Created(r)) if r == visible));
}

#[test]
fn loss_of_a_live_claim_retracts_a_retained_record_without_its_body() {
    let mut s = service();
    s.node.writers = Some(Default::default());
    s.node.judges = [("garden".into(), 42)].into();
    let db = &s.store;
    let c = light().collection();
    let claim = || {
        let w = db.connect(&s.writers, Some(42)).unwrap();
        db.claim_described(w, std::slice::from_ref(&c), PUBLIC)
            .unwrap();
        w
    };
    let w = claim();
    db.persist(w, std::slice::from_ref(&c)).unwrap();
    let row = db.create(w, light(), b"note: retained\n".to_vec()).unwrap();
    let held = Grant {
        who: Some(42),
        ..Grant::default()
    };
    let stream = watch(&s, held.clone(), Some(c.clone()));
    assert!(
        matches!(stream.try_recv(), Ok(Event::Snapshot(rows)) if rows == std::slice::from_ref(&row))
    );
    let opening = s.catalog(Some(&held), Some("garden"));
    // Even an unchanged row seen on consecutive refreshes must be
    // retracted as soon as the reader loses its claim.
    db.state().refresh_views();
    db.state().refresh_views();
    db.release(w);
    assert!(
        opening
            .counts()
            .contains(&(c.clone(), 1, row.spec.len() as u64))
    );
    assert!(
        !s.catalog(Some(&held), Some("garden"))
            .counts()
            .iter()
            .any(|(ty, _, bytes)| ty == &c && *bytes > 0)
    );
    assert!(
        matches!(stream.try_recv(), Ok(Event::Deleted(r)) if r.key == light() && r.spec.is_empty() && r.version == 0 && r.finalizers.is_empty())
    );
    assert!(
        s.reader(&mut db.state(), Some(&held))
            .list(&c, None)
            .is_empty()
    );
    claim();
    assert!(matches!(stream.try_recv(), Ok(Event::Created(r)) if r == row));
}

#[test]
fn replacement_of_a_voucher_ends_the_old_watch_even_on_another_collection() {
    use crate::server::{GRANT, ON_BEHALF};
    let s = service();
    let db = &s.store;
    let w = db.writer();
    let voucher = Key::of(GRANT, "call");
    let key = light();
    db.claim_described(
        w,
        &[voucher.collection(), key.collection()],
        "description: A report.\n",
    )
    .unwrap();
    let issued = db
        .create(
            w,
            voucher.clone(),
            b"requester: gardener\npermissions: r:garden.Light\n".to_vec(),
        )
        .unwrap();
    db.create(w, key.clone(), b"note: sunlight\n".to_vec())
        .unwrap();

    let mut request = tonic::Request::new(());
    request
        .metadata_mut()
        .insert(ON_BEHALF, "grant:call".parse().unwrap());
    let mut held = grant(&["r:garden.Light"]);
    held.evidence = Evidence::capture(&db.state(), &request).unwrap();
    let stream = watch(&s, held.clone(), Some(key.collection()));
    assert!(matches!(stream.try_recv(), Ok(Event::Snapshot(rows)) if rows.len() == 1));

    // Even a broader replacement belongs to a different request.
    db.update(
        w,
        &voucher,
        issued.version,
        b"requester: someone-else\npermissions: all\n".to_vec(),
    )
    .unwrap();
    assert!(
        s.reader(&mut db.state(), Some(&held))
            .list(&key.collection(), None)
            .is_empty()
    );
    assert!(
        matches!(stream.try_recv(), Ok(Event::Deleted(r)) if r.key == key && r.spec.is_empty())
    );
    assert!(matches!(stream.try_recv(), Err(TryRecvError::Disconnected)));
}

#[test]
fn configuration_keeps_its_behavior_during_a_writer_restart() {
    let s = service();
    let db = &s.store;
    let w = db.writer();
    let c = Collection::of("garden.Target.v1.configuration");
    let key = Key::new(c.namespace(), &c.r#type, "bed");
    db.claim_intent(
        w,
        std::slice::from_ref(&c),
        None,
        "description: A light target.\n",
    )
    .unwrap();
    db.write_intents(
        std::slice::from_ref(&c),
        &[(key, format!("source: {SOIL}\n").into_bytes())],
    )
    .unwrap();
    let held = grant(&["r:garden.Target"]);
    let list = || s.reader(&mut db.state(), Some(&held)).list(&c, None);
    let before = list();
    assert_eq!(before.len(), 1);
    let stream = watch(&s, held.clone(), Some(c.clone()));
    db.release(w);
    assert_eq!(s.class(c.namespace(), &c.r#type), pki::Class::Config);
    assert_eq!(list(), before);
    assert!(matches!(stream.try_recv(), Ok(Event::Snapshot(rows)) if rows == before));
    assert!(matches!(stream.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn two_readers_follow_one_report_through_withdrawal_and_removal() {
    let s = service();
    let db = &s.store;
    let w = db.writer();
    let key = light();
    let c = key.collection();
    db.claim_described(w, std::slice::from_ref(&c), &format!("{PUBLIC}{PRIVATE}"))
        .unwrap();
    let spec = |note: &str| format!("note: {note}\nsource: {SOIL}\n").into_bytes();
    let first = db.create(w, key.clone(), spec("first")).unwrap();

    // Both readers can follow revisions. Only one can follow the source.
    // Neither asked for the private field through a writer session.
    let gardener = watch(&s, grant(&["r:garden.Light"]), Some(c.clone()));
    let steward = watch(&s, grant(&["r:garden.Light", "r:private.Soil"]), Some(c));
    db.update(w, &key, first.version, spec("second")).unwrap();
    db.add_finalizer(&key, "mirror").unwrap();
    db.delete(w, &key, db.get(&key).unwrap().version).unwrap();
    db.remove_finalizer(&key, "mirror").unwrap();
    assert!(db.get(&key).is_none());

    for (stream, sees_source) in [(gardener, false), (steward, true)] {
        let events: Vec<_> = stream.try_iter().collect();
        let [
            Event::Snapshot(initial),
            Event::Updated(edit),
            Event::Updated(held),
            Event::Updated(withdrawn),
            Event::Deleted(gone),
        ] = events.as_slice()
        else {
            panic!("expected one snapshot followed by four transitions");
        };
        assert_eq!(initial.len(), 1);
        assert_eq!(initial[0].version, first.version);
        assert_eq!(edit.version, first.version + 1);
        assert_eq!(held.finalizers, ["mirror"]);
        assert_eq!(withdrawn.phase, crate::Phase::Deleting);
        for r in [&initial[0], edit, held, withdrawn, gone] {
            let text = std::str::from_utf8(&r.spec).unwrap();
            assert!(text.contains(crate::sensitive::MASK));
            assert!(!text.contains("first") && !text.contains("second"));
            assert_eq!(text.contains(SOIL), sees_source);
        }
    }
}

#[test]
fn a_recovered_note_uses_the_new_mask_before_any_reader_sees_it() {
    let key = light();
    let c = key.collection();
    let claimed = std::slice::from_ref(&c);
    let old = Store::new();
    let writer = old.writer();
    old.claim_described(writer, claimed, PUBLIC).unwrap();
    old.persist(writer, claimed).unwrap();
    let schema = Key::new("garden", &format!("{LIGHT}.schema"), "default");
    let text = old.get(&schema).unwrap().spec;
    let s = service();
    let allowed = grant(&["r:garden.Light"]);
    let read = watch(&s, allowed.clone(), Some(c.clone()));
    let hidden = watch(&s, grant(&[]), Some(c.clone()));
    for stream in [&read, &hidden] {
        assert!(matches!(stream.try_recv(), Ok(Event::Snapshot(rows)) if rows.is_empty()));
    }
    s.store.restore_history(vec![
        (key.clone(), b"note: private\n".to_vec()),
        (schema, text),
    ]);
    let owner = s.store.writer();
    s.store
        .claim_described(owner, claimed, &format!("{PUBLIC}{PRIVATE}"))
        .unwrap();
    assert!(matches!(read.try_recv(), Err(TryRecvError::Empty)));
    s.store.persist(owner, claimed).unwrap();
    let masked = s.read_list(Some(&allowed), "gardener", &c, None).unwrap();
    assert_eq!(masked.len(), 1);
    assert!(String::from_utf8_lossy(&masked[0].spec).contains(crate::sensitive::MASK));
    assert!(matches!(read.try_recv(), Ok(Event::Created(r)) if r == masked[0]));
    assert!(matches!(hidden.try_recv(), Err(TryRecvError::Empty)));
    assert_eq!(s.store.get(&key).unwrap().spec, b"note: private\n");
}

// Run the connection comparison through the same locked reservation and
// disclosure checks as a socket reader. A judge can inspect the input,
// and a separate read permission controls the answer.
pub(crate) fn completed_inspection() -> (
    Reservation,
    impl Fn(&Reservation, bool, bool) -> (bool, bool),
) {
    let mut service = service();
    let (owner, request, result) = inspection(&mut service, false);
    let (_, issued) = service.store.ask_reserved(request, vec![]).unwrap();
    service
        .store
        .create(owner, result, b"phase: done\n".to_vec())
        .unwrap();
    (issued, move |receipt, input, output| {
        let mut held = grant(&[]);
        held.who = input.then_some(43);
        if output {
            held.permissions.push("r:garden.Inspection".into());
        }
        let live = service.store.state().matching(receipt).is_some();
        let visible = matches!(
            service.read_outcome(Some(&held), "gardener", receipt),
            Some((Stage::Reported(Reply::Done), Some(_)))
        );
        (live, visible)
    })
}

#[test]
fn a_clock_and_apply_number_can_repeat_after_restart() {
    let ask = || {
        let mut service = service();
        let (_, key, _) = inspection(&mut service, false);
        let receipt = service
            .store
            .ask_numbered(&key.collection(), 17, 9, vec![])
            .unwrap();
        assert_eq!(receipt.request.id, receipt.result.id);
        let suffix = receipt.request.id.strip_prefix("17.9.").unwrap();
        assert_eq!(suffix.len(), 32);
        assert!(suffix.bytes().all(|b| b.is_ascii_hexdigit()));
        receipt
    };
    let yesterday = ask();
    let today = ask();
    assert_ne!(yesterday.request, today.request);
    assert_ne!(yesterday.result, today.result);
}

#[test]
fn marked_opening_matches_the_disclosed_watch_without_unmarked_payloads() {
    let s = service();
    let db = &s.store;
    let w = db.writer();
    let busy = Key::of("garden.Activity.v1.state", "events");
    db.claim_described(w, &[light().collection()], &format!("{PUBLIC}{PRIVATE}"))
        .unwrap();
    db.claim_unmarked_described(w, &[busy.collection()], PUBLIC)
        .unwrap();
    db.create(w, light(), b"note: keep this private\n".to_vec())
        .unwrap();
    db.create(w, busy.clone(), b"note: exclude this report\n".to_vec())
        .unwrap();
    for held in [grant(&["r"]), grant(&["r:garden.Light"]), grant(&[])] {
        let Event::Snapshot(full) = watch(&s, held.clone(), None).recv().unwrap() else {
            panic!("no opening")
        };
        let rows = s.reader(&mut db.state(), Some(&held)).marked_snapshot();
        assert!(!rows.iter().any(|r| r.key == busy));
        assert_eq!(
            crate::telemetry::select(&rows, |o| o.marked).collect::<Vec<_>>(),
            crate::telemetry::select(&full, |o| o.marked).collect::<Vec<_>>()
        );
        assert!(rows.iter().all(|r| full.contains(r)));
    }
    let held = grant(&["r:garden.Light"]);
    let rows = s.reader(&mut db.state(), Some(&held)).marked_snapshot();
    assert!(
        rows.iter().any(|r| r.key == light()
            && String::from_utf8_lossy(&r.spec).contains(crate::sensitive::MASK))
    );
}

#[test]
fn a_previously_visible_source_is_rechecked_when_its_target_loses_a_claim() {
    let mut s = service();
    s.node.writers = Some(Default::default());
    s.node.judges = [("private".into(), 42)].into();
    let db = &s.store;
    let target = db.connect(&s.writers, Some(42)).unwrap();
    let soil = Collection::of("private.Soil.v1.state");
    db.claim_described(target, &[soil], PUBLIC).unwrap();
    let w = db.writer();
    let c = light().collection();
    db.claim_described(w, std::slice::from_ref(&c), PUBLIC)
        .unwrap();
    let raw = db
        .create(
            w,
            light(),
            format!("note: report\nsource: {SOIL}\n").into_bytes(),
        )
        .unwrap();
    let mut held = grant(&["r:garden.Light"]);
    held.who = Some(42);
    let stream = watch(&s, held, Some(c));
    assert!(
        matches!(stream.try_recv(), Ok(Event::Snapshot(rows)) if rows == std::slice::from_ref(&raw))
    );
    db.state().refresh_views();
    db.state().refresh_views();
    db.release(target);
    let Event::Updated(filtered) = stream.try_recv().unwrap() else {
        panic!("missing link withdrawal")
    };
    assert_eq!(filtered.version, raw.version);
    let text = String::from_utf8(filtered.spec).unwrap();
    assert!(text.contains("report") && !text.contains(SOIL));
    assert_eq!(db.get(&light()), Some(raw));
}

#[test]
fn the_first_disclosure_and_each_edit_identify_independent_bodies() {
    let s = service();
    let db = &s.store;
    let writer = db.writer();
    let key = light();
    let collection = key.collection();
    db.claim_described(writer, std::slice::from_ref(&collection), PUBLIC)
        .unwrap();
    let original = db
        .create(writer, key.clone(), b"note: original\n".to_vec())
        .unwrap();
    let mut view = s.subscription(Some(grant(&["r:garden.Light", "r:private.Soil"])));
    assert_eq!(
        view.opening(&mut db.state(), Some(&collection)),
        std::slice::from_ref(&original)
    );
    assert!(view.independent(&key));

    // Even a link disclosed verbatim needs a new decision if its target
    // changes owners. A later independent body must earn its own witness.
    let linked = db
        .update(
            writer,
            &key,
            original.version,
            format!("note: linked\nsource: {SOIL}\n").into_bytes(),
        )
        .unwrap();
    assert!(
        matches!(view.project(&mut db.state(), &Event::Updated(linked.clone())), Some(Event::Updated(row)) if row == linked)
    );
    assert!(!view.independent(&key));
    let next = db
        .update(writer, &key, linked.version, b"note: final\n".to_vec())
        .unwrap();
    assert!(matches!(
        view.project(&mut db.state(), &Event::Updated(next.clone())),
        Some(Event::Updated(_))
    ));
    assert!(view.independent(&key));
    assert!(
        view.project(&mut db.state(), &Event::Deleted(next))
            .is_some()
    );
    assert!(!view.independent(&key));
}

#[test]
fn a_new_mask_changes_the_view_of_an_unchanged_history_body() {
    let s = service();
    let db = &s.store;
    let w = db.writer();
    let key = Key::of("history.Blob.v1.state", "example");
    let c = key.collection();
    db.claim_described(w, std::slice::from_ref(&c), PUBLIC)
        .unwrap();
    let raw = db
        .create(w, key.clone(), b"note: private\n".to_vec())
        .unwrap();
    let stream = watch(&s, grant(&["r:history.Blob"]), Some(c));
    assert!(
        matches!(stream.try_recv(), Ok(Event::Snapshot(rows)) if rows == std::slice::from_ref(&raw))
    );
    db.state().refresh_views();
    db.state().refresh_views();
    assert!(matches!(stream.try_recv(), Err(TryRecvError::Empty)));

    // A different collection supplied the rule, without a new revision
    // of the blob or a change to the reader's permission.
    db.claim_described(
        db.writer(),
        &[light().collection()],
        &format!("{PUBLIC}{PRIVATE}"),
    )
    .unwrap();
    let Event::Updated(masked) = stream.try_recv().unwrap() else {
        panic!("missing mask")
    };
    assert_eq!(masked.version, raw.version);
    let text = String::from_utf8(masked.spec).unwrap();
    assert!(text.contains(crate::sensitive::MASK) && !text.contains("private"));
    assert_eq!(db.get(&key), Some(raw));
}

#[test]
fn final_opening_includes_empty_declarations_and_only_disclosed_persistent_rows() {
    let s = service();
    let db = &s.store;
    let w = db.writer();
    let kept = light().collection();
    let empty = Collection::of("garden.Empty.v1.state");
    let transient = Key::of("garden.Sample.v1.state", "bed");
    db.claim_described(
        w,
        &[kept.clone(), empty.clone()],
        &format!("{PUBLIC}{PRIVATE}"),
    )
    .unwrap();
    db.persist(w, &[kept, empty]).unwrap();
    db.claim_described(w, &[transient.collection()], PUBLIC)
        .unwrap();
    db.create(w, transient.clone(), b"note: transient\n".to_vec())
        .unwrap();
    db.create(w, light(), b"note: secret\n".to_vec()).unwrap();
    for held in [grant(&["r"]), grant(&["r:garden.Light"]), grant(&[])] {
        let Event::Snapshot(full) = watch(&s, held.clone(), None).recv().unwrap() else {
            panic!("no opening")
        };
        let rows = s.reader(&mut db.state(), Some(&held)).persisted_snapshot();
        let expected = full
            .into_iter()
            .filter(|r| {
                matches!(
                    r.key.r#type.as_str(),
                    LIGHT | "garden.Light.v1.state.schema" | "garden.Empty.v1.state.schema"
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(rows, expected);
    }
    let rows = s.reader(&mut db.state(), None).persisted_snapshot();
    assert_eq!(rows.len(), 3);
    assert!(
        rows.iter().any(|r| r.key == light()
            && String::from_utf8_lossy(&r.spec).contains(crate::sensitive::MASK))
    );
}

#[test]
fn catalog_is_a_single_disclosure_even_if_a_writer_retires_before_counting() {
    let s = service();
    let db = &s.store;
    let w = db.writer();
    let key = light();
    let c = key.collection();
    db.claim_described(w, std::slice::from_ref(&c), &format!("{PUBLIC}{PRIVATE}"))
        .unwrap();
    db.create(
        w,
        key,
        format!("note: confidential\nsource: {SOIL}\n").into_bytes(),
    )
    .unwrap();
    let gardener = grant(&["r:garden.Light"]);
    let steward = grant(&["r:garden.Light", "r:private.Soil"]);
    let visible = |grant| {
        s.reader(&mut db.state(), Some(grant)).list(&c, None)[0]
            .spec
            .len() as u64
    };
    let restricted = visible(&gardener);
    let complete = visible(&steward);
    assert!(restricted < complete);
    let small = s.catalog(Some(&gardener), Some("garden"));
    let large = s.catalog(Some(&steward), Some("garden"));
    // The mutation and another read must both finish before either catalog
    // consumes its bodies. No timing threshold is needed to prove this.
    db.release(w);
    assert!(db.get(&light()).is_none());
    assert!(small.counts().contains(&(c.clone(), 1, restricted)));
    assert!(large.counts().contains(&(c, 1, complete)));
}
