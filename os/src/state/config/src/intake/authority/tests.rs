// SPDX-License-Identifier: MPL-2.0

//! Exercise the boundary between checking an author and dispatching
//! their action. No clock, background owner, or live signer is needed.
use super::*;
use store::server::Kept;

const CHECK: &str = "api:\n  namespace: garden\n  kind: Vent\n  version: v1\n  facet: check\n";
const DUTY: &str = "api:\n  namespace: garden\n  kind: Duty\n  version: v1\n  facet: configuration\nspec:\n  name: daily\n  check: garden.Vent.v1.check\n";

fn vent() -> Collection {
    Collection::of("garden.Vent.v1.check")
}

fn garden() -> Intake {
    let db = Arc::new(Store::new());
    let writer = db.writer();
    db.claim_intent(
        writer,
        &[vent()],
        Some(Duration::from_secs(30)),
        "description: Inspect the vent.\nresult: garden.Inspection.v1.result\n",
    )
    .unwrap();
    db.claim_described(
        writer,
        &[Collection::of("garden.Inspection.v1.result")],
        "description: The inspection.\n",
    )
    .unwrap();
    db.claim_intent(
        writer,
        &[Collection::of("garden.Duty.v1.configuration")],
        None,
        concat!(
            "description: A duty.\ntype: map\nfields:\n",
            "  - name: name\n    type: text\n    description: The duty.\n",
            "  - name: check\n    type: text\n    grants: x\n    description: What to inspect.\n"
        ),
    )
    .unwrap();
    let mut intake = prepared(db, Duration::ZERO).unwrap();
    intake.signing = false;
    intake
}

fn author(permissions: Option<Vec<String>>) -> Caller {
    Caller {
        permissions,
        requester: "gardener".into(),
        user: None,
        signed: None,
        memory: None,
        console: false,
        on_behalf: false,
        replays: false,
        only: None,
        member: None,
    }
}

#[test]
fn on_node_new_work_waits_for_the_committed_slot() {
    let mut intake = garden();
    intake.installed = true;
    for text in [DUTY, CHECK] {
        let (accepted, rows) = intake.apply(text, None, &author(None));
        assert!(!accepted);
        assert!(
            refusal(&rows).contains(crate::persistence::WAITING),
            "{rows:?}"
        );
    }
    assert!(intake.store.list(&vent()).is_empty());
    assert!(intake.store.list(&Collection::of(APPLIED)).is_empty());
}

fn envelope_for(text: &str) -> Signed {
    let header = envelope::Header {
        name: "routine".into(),
        serial: 1,
        parents: vec![],
        members: None,
        except: vec![],
        content: envelope::Digest::of(text.as_bytes()),
        waves: None,
        soak: "10m".into(),
        signer: "gardener".into(),
    };
    Signed {
        signer: "gardener".into(),
        signature: vec![],
        envelope: Some(header.encode()),
    }
}

#[test]
fn a_waiting_envelope_keeps_the_issuers_permissions_in_the_published_request() {
    let intake = garden();
    let mut caller = author(Some(vec!["x:garden.Vent".into()]));
    caller.signed = Some(envelope_for(CHECK));
    let header = caller.signed.as_ref().unwrap().envelope.as_deref().unwrap();
    // A failure to publish must hold the original action and its grant.
    // Inspect the action only after the real history write succeeds.
    let mut stream = Stream::default();
    let turn = stream.begin().unwrap();
    let accepted = intake
        .envelope(turn.number(), header, CHECK, &caller, None)
        .unwrap();
    turn.record(accepted.evidence, accepted.due);
    assert!(stream.publish(|_, _| Err("unavailable")).is_err());
    assert!(stream.begin().is_err());
    assert!(intake.store.list(&vent()).is_empty());
    let (number, due) = stream
        .publish(|number, entry| {
            let applied = intake.store.configuration().name(Role::Applied);
            let key = Key::new(NAMESPACE, applied, &number.to_string());
            intake
                .store
                .create(intake.writer, key, entry.clone())
                .map(drop)
        })
        .unwrap()
        .unwrap();
    assert_eq!(number, 1);
    assert!(
        stream
            .publish::<()>(|_, _| panic!("already published"))
            .unwrap()
            .is_none()
    );
    let (document, application, _) = due.unwrap();
    let receipt = application.reserve(&vent(), 1, 1, document.spec).unwrap();
    let record = intake.store.get(receipt.request()).unwrap();
    let read = store::Read::of(&record.spec);
    assert_eq!(
        read.all("permissions").collect::<Vec<_>>(),
        ["x:garden.Vent"]
    );
    assert_eq!(
        read.get("requester"),
        Some("envelope routine serial 1, signed by gardener")
    );
}

#[test]
fn a_signer_can_give_a_duty_only_the_actions_it_holds() {
    let intake = garden();
    let duty = parse(DUTY).unwrap().pop().unwrap();
    let seal = |rights: &[&str]| Seal {
        signed: envelope_for(DUTY),
        issuer: Issuer::signer(rights.iter().map(|right| (*right).to_owned()).collect()),
    };
    let limited = seal(&["w:garden.Duty"]);
    assert!(
        limited
            .check(&intake, &duty)
            .unwrap()
            .contains("signer may not run")
    );
    assert!(
        seal(&["w:garden.Duty", "x:garden.Vent"])
            .check(&intake, &duty)
            .is_none()
    );
    let request = parse(CHECK).unwrap().pop().unwrap();
    assert!(limited.check(&intake, &request).is_some());
    assert_eq!(
        limited.caller("an envelope".into()).permissions,
        Some(vec!["w:garden.Duty".into()])
    );

    // A restorer with every permission cannot take the author's place.
    let mut restorer = author(None);
    restorer.replays = true;
    let replay = Application::direct(&intake.store, restorer).unwrap();
    let authors = [(duty.id(), limited.issuer)].into();
    let (accepted, verdicts) = intake.decide(
        1,
        DUTY,
        None,
        Origin::Restore(replay, authors),
        &mut None,
        &mut Some("gardener".into()),
    );
    assert!(!accepted);
    assert!(
        refusal(&verdicts).contains("signer may not run"),
        "{verdicts:?}"
    );
    assert!(intake.store.list(&vent()).is_empty());
}

#[test]
fn a_serialized_request_cannot_be_replayed_as_a_setting() {
    let intake = garden();
    let kept = Kept {
        text: CHECK.to_owned(),
        base: None,
        signed: None,
    };
    let (accepted, verdicts) = intake.restore(&[kept], &author(None));
    assert!(!accepted);
    assert!(
        refusal(&verdicts).contains("cannot run a request"),
        "{verdicts:?}"
    );
    assert!(intake.store.list(&vent()).is_empty());
}
