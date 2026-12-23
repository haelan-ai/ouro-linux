// SPDX-License-Identifier: MPL-2.0

//! Exercise real request admission, publication and the owner's reads on
//! a private test socket. Only the storage observation and TPM receipt are
//! supplied by the test. No signal is sent and no firmware is touched.

use super::*;
use crate::handoff::CHECKPOINT;
use store::{Collection, Event, Written, client::Reply};

const LIMIT: Duration = Duration::from_secs(5);
const ANSWER: Described = Described::new_answer(
    "boot.SecureBoot.v1.result",
    "an authenticated update in the fixture",
    &[
        Observed {
            name: "phase",
            shape: Shape::Choice(&["staged", "rebooting", "failed"]),
            nature: Nature::Fact,
            description: "the current stage",
        },
        Observed {
            name: "requester",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the caller",
        },
        Observed {
            name: "reason",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "why the update stopped",
        },
    ],
);

#[test]
fn staged_releases_intake_and_the_checkpoint_precedes_rebooting() {
    let mut caller = crate::tests::node("handoff");
    let path = std::env::temp_dir().join(format!("config-{}-handoff.sock", std::process::id()));
    let request = Collection::of("boot.SecureBoot.v1.action");
    let handoffs = Collection::of(BOOT.r#type());
    let mut owner = Client::connect(&path).unwrap();
    owner
        .claim_persisted_described(
            std::slice::from_ref(&handoffs),
            true,
            &BOOT.published(&[], &[]),
        )
        .unwrap();
    owner
        .claim_request(
            &request,
            Duration::from_secs(3600),
            "description: stage a write\n",
            ANSWER.r#type(),
        )
        .unwrap();
    owner
        .claim_described(
            &[Collection::of(ANSWER.r#type())],
            &ANSWER.published(&[], &[]),
        )
        .unwrap();
    let binding = caller.request_binding(&request).unwrap();
    let watch = |kind| {
        let mut stream = Client::connect(&path).unwrap().watch(kind).unwrap();
        stream.set_timeout(Some(LIMIT));
        assert!(matches!(stream.next_event().unwrap(), Event::Snapshot(_)));
        stream
    };
    let mut requests = watch(&request);
    let mut markers = watch(&handoffs);
    let mut history = Client::connect(&path).unwrap();
    history
        .claim_described(
            &[Collection::of("history.Change.v1.state")],
            "description: a change\n",
        )
        .unwrap();
    history
        .claim_unmarked_described(
            &[Collection::of(CHECKPOINT.r#type())],
            &CHECKPOINT.published(&[], &[]),
        )
        .unwrap();

    let responder = thread::spawn(move || {
        let Event::Created(request) = requests.next_event().unwrap() else {
            panic!("missing request")
        };
        let fields = Read::of(&request.spec);
        let who = fields.get("requester").unwrap().to_owned();
        let source = request.key.to_string();
        let key = Key::of(ANSWER.r#type(), &request.key.id);
        let staged = owner
            .create(
                key.clone(),
                ANSWER.write_answer("staged", &[], &who, &source),
            )
            .unwrap();
        assert_eq!(
            transition_on(&mut owner, &staged, BOOT_ID, LIMIT, None).unwrap(),
            Persistence::Checkpointed
        );
        let asking = owner
            .update(
                &key,
                staged.version,
                ANSWER.write_answer("rebooting", &[], &who, &source),
            )
            .unwrap();
        (owner, asking, who, source)
    });

    // The caller returns while the owner is still waiting for history.
    let accepted = caller
        .submit_request(
            "api:\n  namespace: boot\n  kind: SecureBoot\n  version: v1\n  facet: action\n",
            &binding,
            None,
        )
        .unwrap()
        .into_result()
        .unwrap();
    let read = |caller: &mut Client| caller.read_report(&accepted.receipt).unwrap().unwrap();
    let (reply, staged) = read(&mut caller);
    assert_eq!(reply, Reply::Acknowledged);
    assert_eq!(Read::of(&staged.spec).get("phase"), Some("staged"));

    // Ordinary admission and new broad reads yield to the admitted
    // transition. Scoped progress reads and history must remain available.
    assert!(
        caller
            .types(None)
            .unwrap_err()
            .to_string()
            .contains("deferred")
    );
    caller.types(Some("boot")).unwrap();
    assert!(
        caller
            .submit_request(
                "api:\n  namespace: boot\n  kind: SecureBoot\n  version: v1\n  facet: action\n",
                &binding,
                None,
            )
            .unwrap()
            .into_result()
            .is_err()
    );
    let Event::Created(marker) = markers.next_event().unwrap() else {
        panic!("missing marker")
    };
    let handoff = Handoff::pending(&marker.key, &marker.spec, BOOT_ID).unwrap();
    let mut admissions = Admissions::default();
    assert!(!admissions.admits(&handoff));
    for row in history.list(&Collection::of(crate::APPLIED)).unwrap() {
        admissions.remember(row.key.id.parse().unwrap(), &Read::of(&row.spec));
    }
    assert!(admissions.admits(&handoff));
    let index = Hash([7; 32]);
    history
        .create(
            Key::of("history.Change.v1.state", "11"),
            Written::sent(format!("checkpointed: {index}\n").into_bytes()),
        )
        .unwrap();
    history
        .create(handoff.key(), handoff.receipt(11, index))
        .unwrap();
    let (mut owner, asking, who, source) = responder.join().unwrap();
    let (reply, later) = read(&mut caller);
    assert_eq!(reply, Reply::Acknowledged);
    assert_eq!(Read::of(&later.spec).get("phase"), Some("rebooting"));
    // A failed signal can still be reported to the original caller.
    owner
        .update(
            &asking.key,
            asking.version,
            ANSWER.write_failed("signal refused", &who, &source),
        )
        .unwrap();
    assert_eq!(read(&mut caller).0, Reply::Failed);
    caller.types(None).unwrap();
}

#[test]
fn a_lost_reply_allows_observation_but_never_a_second_write() {
    let mut client = crate::tests::node("lost-handoff");
    let mut writes = 0;
    let mut polls = 0;
    let mut attempt = Attempt::default();
    let proof = wait(&mut client, LIMIT, |_| {
        polls += 1;
        if let Some(error) = attempt.submit(|| {
            writes += 1;
            store::client::Error::Io(std::io::ErrorKind::TimedOut.into())
        }) {
            return Err(error.into());
        }
        Ok((polls == 3).then_some(7))
    })
    .unwrap();
    assert_eq!((proof, writes, polls), (7, 1, 3));
    let mut calls = 0;
    let refused = wait::<()>(&mut client, LIMIT, |_| {
        calls += 1;
        Err("changed identity".into())
    });
    assert!(refused.is_err());
    assert_eq!(calls, 1);
}
