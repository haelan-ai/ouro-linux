// SPDX-License-Identifier: MPL-2.0

use super::*;
use std::{fs, os::unix::net::UnixListener, process};
use store::{
    Event,
    client::{Acceptance, Client, Decision},
    request::Binding,
};

const CHECK: &str = "api:\n  namespace: garden\n  kind: Inspect\n  version: v1\n  facet: check\n";
const RESULT_TYPE: &str = "garden.Finding.v7.result";
const FINDING: Described = Described::new(RESULT_TYPE, "what the gardener found", &[]);

/// One owner acknowledges one inspection. The reservation stays live
/// while the intake tries to publish the decision that started it.
fn inspect(
    client: &mut Client,
    store: &Store,
    owner: Writer,
    binding: &Binding,
) -> Decision<Acceptance, Vec<Verdict>> {
    let requests = store.watch(&binding.request);
    assert!(matches!(
        requests.recv_timeout(TIMEOUT),
        Ok(Event::Snapshot(_))
    ));
    thread::scope(|scope| {
        scope.spawn(move || {
            let Event::Created(record) = requests.recv_timeout(TIMEOUT).unwrap() else {
                panic!("expected a new inspection")
            };
            let answer = FINDING.write_text("phase: running\n".to_owned()).unwrap();
            store
                .create(owner, binding.key(&record.key.id), answer)
                .unwrap();
        });
        client.submit_request(CHECK, binding, None).unwrap()
    })
}

#[test]
fn a_collision_delays_history_without_reissuing_the_request() {
    // Prepare the intake without background workers. Only this test
    // decides when to tick, so each retry is observable.
    let store = Arc::new(Store::new());
    let intake = Arc::new(prepared(Arc::clone(&store), TIMEOUT).unwrap());
    let applied = store.configuration().name(Role::Applied);
    let first = Key::new(NAMESPACE, applied, "1");
    let second = Key::new(NAMESPACE, applied, "2");
    let occupied = APPLIED_RECORD.write_fields(&[(
        crate::field!(APPLIED_RECORD, "requester"),
        "someone else".to_owned(),
    )]);
    let collision = store
        .create(intake.writer, first.clone(), occupied)
        .unwrap();

    let owner = store.writer();
    let input = Collection::new("garden", "garden.Inspect.v1.check");
    let output = Collection::new("garden", RESULT_TYPE);
    store
        .claim_described(owner, &[output], "description: the gardener's answer\n")
        .unwrap();
    store
        .claim_intent(
            owner,
            std::slice::from_ref(&input),
            Some(Duration::from_secs(3600)),
            &format!("description: inspect the garden\nresult: {RESULT_TYPE}\n"),
        )
        .unwrap();

    // Use a real client. Both the pending decision and its receipt
    // must reach the caller in the very same reply.
    let path = std::env::temp_dir().join(format!("config-{}-history.sock", process::id()));
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let served = Arc::clone(&store);
    let hook = Arc::clone(&intake);
    thread::spawn(move || store::server::serve_with_intake(served, listener, Some(hook)));
    let mut client = Client::connect_once(&path).unwrap();
    let binding = client.request_binding(&input).unwrap();
    fs::remove_file(path).unwrap();
    let Decision::AwaitingPublication(accepted) = inspect(&mut client, &store, owner, &binding)
    else {
        panic!("the inspection started but its history could not be published")
    };
    let receipt = accepted.receipt;
    let address = format!("{}/{}", input.r#type, receipt.request().id);
    let answer = client.read_report(&receipt).unwrap().unwrap().1;
    assert_eq!(answer.key, *receipt.result());
    assert_eq!(
        client.outcome(&receipt).unwrap().unwrap().stage.label(),
        "running"
    );

    // Capture exactly what the reader would receive, failing delivery so
    // the evidence stays in place. This includes the original time and cause.
    let evidence = {
        let mut stream = intake.applies.lock().unwrap();
        let Err((number, bytes)) = stream.publish(|number, row| Err((number, row.to_bytes())))
        else {
            panic!("the accepted request lost its history")
        };
        assert_eq!(number, 1);
        bytes
    };
    let fields = store::Read::of(&evidence);
    assert_eq!(fields.get("intent"), Some(address.as_str()));
    assert_eq!(
        fields.get("verdict").unwrap(),
        format!("{address}: accepted")
    );
    assert_eq!(fields.get("applied").unwrap().trim_end(), CHECK.trim_end());

    // Finishing the work cannot unblock a later change. Only successful
    // publication can. A refused attempt must consume no new position.
    let done = FINDING.write_text("phase: done\n".to_owned()).unwrap();
    store
        .update(owner, &answer.key, answer.version, done)
        .unwrap();
    intake.tick();
    let Decision::Refused(rows) = client.submit_request(CHECK, &binding, None).unwrap() else {
        panic!("a later request overtook an unpublished decision")
    };
    assert_eq!(rows[0].rejection.as_deref(), Some(WAITING));
    assert_eq!(store.get(&first).unwrap().spec, collision.spec);
    assert!(store.get(&second).is_none());
    assert_eq!(store.list(&input).len(), 1);

    store
        .delete(intake.writer, &first, collision.version)
        .unwrap();
    intake.tick();
    let published = store.get(&first).unwrap();
    assert_eq!(published.spec, evidence);
    assert_eq!(
        client.outcome(&receipt).unwrap().unwrap().stage.label(),
        "done"
    );
    let decisions = store.decisions();
    intake.tick();
    intake.tick();
    assert_eq!(store.decisions(), decisions);
    assert_eq!(store.get(&first).unwrap().version, published.version);
    assert_eq!(store.list(&input).len(), 1);

    let Decision::Accepted(next) = inspect(&mut client, &store, owner, &binding) else {
        panic!("the next inspection should now have its own history")
    };
    assert_ne!(next.receipt.request(), receipt.request());
    let next_address = format!("{}/{}", input.r#type, next.receipt.request().id);
    assert_eq!(
        store::Read::of(&store.get(&second).unwrap().spec).get("intent"),
        Some(next_address.as_str())
    );
}
