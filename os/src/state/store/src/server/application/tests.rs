// SPDX-License-Identifier: MPL-2.0

//! Pause between resolving an authenticated peer and reserving work.
//! A fresh call may use a replacement grant. A queued one never may.
use super::*;
use crate::server::{EditScope, GRANT, Intake, Node, OnBehalf, caller};
use crate::{Key, Read, Verdict, Writer};
use config_api::config_server::Config;
use std::time::Duration;
use tonic::transport::server::Connected;

fn check() -> Collection {
    Collection::of("garden.Vent.v1.check")
}

fn service() -> (Service, Writer) {
    let store = Arc::new(Store::new());
    let writer = store.writer();
    store
        .claim_intent(
            writer,
            &[check()],
            Some(Duration::from_secs(60)),
            "description: Inspect the vent.\nresult: garden.Inspection.v1.result\n",
        )
        .unwrap();
    store
        .claim_described(
            writer,
            &[Collection::of("garden.Inspection.v1.result")],
            "description: The inspection report.\n",
        )
        .unwrap();
    (
        Service {
            node: Node::default(),
            store,
            writers: Arc::default(),
        },
        writer,
    )
}

// Use the same peer credentials as the Unix listener, including when
// the tests run under a user with unrestricted local permissions.
fn request<T: Default>(source: Option<OnBehalf>, agent: Option<&Key>) -> Request<T> {
    let mut call = Request::new(T::default());
    let (peer, _other) = tokio::net::UnixStream::pair().unwrap();
    call.extensions_mut().insert(peer.connect_info());
    if let Some(source) = source {
        call.metadata_mut()
            .insert(ON_BEHALF, source.text().parse().unwrap());
    }
    if let Some(key) = agent {
        call.metadata_mut()
            .insert(AGENT, key.to_string().parse().unwrap());
    }
    call
}

fn issue(s: &Service) -> (Writer, Key, u64) {
    let writer = s.store.writer();
    let key = Key::of(GRANT, "visit");
    s.store
        .claim_described(
            writer,
            &[key.collection()],
            "description: A visitor's grant.\n",
        )
        .unwrap();
    let record = s
        .store
        .create(
            writer,
            key.clone(),
            b"requester: gardener\npermissions: x:garden\n".to_vec(),
        )
        .unwrap();
    (writer, key, record.version)
}

fn reserve(application: Application) -> Result<Reservation> {
    application.reserve(
        &check(),
        1,
        1,
        Value::Map(vec![
            ("requester".into(), Value::Scalar("forged".into())),
            ("permissions".into(), Value::Scalar("all".into())),
        ]),
    )
}

fn stale(s: &Service, application: Application) {
    assert!(!application.current(&s.store));
    let before = s.store.list(&check());
    let why = reserve(application).unwrap_err();
    assert!(matches!(why, Error::Denied(ref text) if text.contains("no longer current")));
    assert_eq!(s.store.list(&check()), before);
    let state = s.store.state();
    assert_eq!(state.asked.len(), before.len());
    assert_eq!(state.answers.len(), before.len());
}

#[tokio::test]
async fn only_the_restorer_can_confirm_a_complete_opening() {
    use crate::server::store_api::{Listed, store_server::Store as Restore};
    let (mut s, _) = service();
    let ready =
        |s: &Service| crate::client::Restored::check(&s.store.conditions(Some("node"))).is_ok();
    let call = || request::<Listed>(None, None);
    assert_eq!(
        Restore::restore(&s, call()).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    let mut page = call();
    s.node.restorer = Some(caller(&page).unwrap());
    page.get_mut().next = Some("next".into());
    assert_eq!(
        Restore::restore(&s, page).await.unwrap_err().code(),
        tonic::Code::InvalidArgument
    );
    assert!(!ready(&s));
    Restore::restore(&s, call()).await.unwrap();
    assert!(ready(&s));
}

#[tokio::test]
async fn a_delegation_cannot_be_forged_replayed_or_sent_to_another_store() {
    let (mut s, _) = service();
    issue(&s);
    let source = OnBehalf::Grant("visit".into());
    let call = request::<()>(Some(source.clone()), None);
    let application = s.application(&call).unwrap();
    assert!(application.current(&s.store));
    assert!(!application.current(&Store::new()));
    assert!(Application::direct(&s.store, application.caller().clone()).is_err());
    assert!(s.application(&Request::new(())).is_err());

    // Even the designated restorer may only restore as itself.
    s.node.restorer = Some(caller(&call).unwrap());
    s.node.intake = Some(Arc::new(RefuseReplay));
    let restore = request::<config_api::KeptApplies>(Some(source.clone()), None);
    assert_eq!(
        s.restore(restore).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    let mut envelope = request::<config_api::ApplyRequest>(Some(source), None);
    envelope.get_mut().envelope = Some("a header".into());
    assert_eq!(
        s.apply(envelope).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );

    // A direct caller can legitimately have no voucher. The API cannot
    // attach an unverified source to that path.
    let direct = request::<()>(None, None);
    assert!(s.application(&direct).unwrap().current(&s.store));
    s.node.api = Some(caller(&call).unwrap());
    assert!(s.application(&call).is_err());
    assert!(s.store.state().asked.is_empty());
}

struct RefuseReplay;

impl Intake for RefuseReplay {
    fn apply(&self, _: &str, _: Option<&Base>, _: &Caller) -> (bool, Vec<Verdict>) {
        panic!("a delegated envelope reached the intake")
    }
    fn restore(&self, _: &[crate::server::Kept], _: &Caller) -> (bool, Vec<Verdict>) {
        panic!("a delegated restore reached the intake")
    }
    fn config(&self, _: EditScope<'_>) -> String {
        unreachable!()
    }
}

#[tokio::test]
async fn a_queued_call_cannot_follow_a_replacement_grant() {
    let (s, _) = service();
    let (issuer, key, version) = issue(&s);
    let call = request::<()>(Some(OnBehalf::Grant("visit".into())), None);
    let waiting = s.application(&call).unwrap();
    assert!(waiting.current(&s.store));
    s.store
        .update(
            issuer,
            &key,
            version,
            b"requester: keeper\npermissions: all\n".to_vec(),
        )
        .unwrap();
    stale(&s, waiting);

    let new = reserve(s.application(&call).unwrap()).unwrap();
    let accepted = s.store.get(new.request()).unwrap();
    assert!(
        Read::of(&accepted.spec)
            .get("requester")
            .unwrap()
            .starts_with("keeper, through user ")
    );
}

#[tokio::test]
async fn an_agent_can_narrow_the_request_but_never_restore_a_withdrawn_right() {
    let (s, _) = service();
    issue(&s);
    let agent = Key::of("garden.Agent.v1.configuration", "watch");
    let kind = agent.collection();
    s.store
        .claim_intent(
            s.store.writer(),
            std::slice::from_ref(&kind),
            None,
            "description: An assistant.\n",
        )
        .unwrap();
    let configure = |permissions: &str| {
        s.store
            .write_intents(
                std::slice::from_ref(&kind),
                &[(
                    agent.clone(),
                    format!("permissions:\n  - {permissions}\n").into_bytes(),
                )],
            )
            .unwrap();
    };
    let call = request::<()>(Some(OnBehalf::Grant("visit".into())), Some(&agent));
    assert!(s.application(&call).is_err());
    configure("x:garden.Vent");
    assert!(s.application(&request::<()>(None, Some(&agent))).is_err());
    let waiting = s.application(&call).unwrap();
    configure("x:garden.Light");
    stale(&s, waiting);
    assert!(reserve(s.application(&call).unwrap()).is_err());
    assert!(s.store.state().asked.is_empty());

    configure("x:garden.Vent");
    let accepted = reserve(s.application(&call).unwrap()).unwrap();
    let record = s.store.get(accepted.request()).unwrap();
    let fields = Read::of(&record.spec);
    assert!(
        fields
            .get("requester")
            .unwrap()
            .starts_with("gardener, through user ")
    );
    assert_eq!(
        fields.all("permissions").collect::<Vec<_>>(),
        ["x:garden.Vent"]
    );
}

#[tokio::test]
async fn a_document_and_its_granting_schema_must_still_be_current() {
    let (mut s, _) = service();
    let document = Key::of("garden.Duty.v1.configuration", "daily");
    let kind = document.collection();
    let call = request::<()>(Some(OnBehalf::Document(document.clone())), None);
    s.node.owners = Some([("garden".into(), vec![caller(&call).unwrap()])].into());
    let writer = s.store.writer();
    let schema = concat!(
        "description: A duty.\ntype: map\nfields:\n",
        "  - name: check\n    type: text\n    grants: x\n    description: What to inspect.\n",
    );
    s.store
        .claim_intent(writer, std::slice::from_ref(&kind), None, schema)
        .unwrap();
    let settings = |value: &str| {
        s.store
            .write_intents(
                std::slice::from_ref(&kind),
                &[(document.clone(), value.as_bytes().to_owned())],
            )
            .unwrap();
    };
    settings("check: garden.Vent.v1.check\n");
    let waiting = s.application(&call).unwrap();
    assert!(waiting.permits(&check()));
    settings("check: garden.Vent.v1.check\nnote: afternoon\n");
    stale(&s, waiting);
    let waiting = s.application(&call).unwrap();
    let original = s.store.get(&document).unwrap();
    s.store.release(writer);
    // A replacement can accept the very same settings and grant the
    // same right. Changing just the granting schema invalidates the call.
    s.store
        .claim_intent(
            s.store.writer(),
            std::slice::from_ref(&kind),
            None,
            &schema.replace("A duty.", "The daily duty."),
        )
        .unwrap();
    assert_eq!(s.store.get(&document).unwrap(), original);
    assert!(s.application(&call).unwrap().permits(&check()));
    stale(&s, waiting);
}

#[tokio::test]
async fn a_finished_or_reused_request_cannot_vouch_for_a_waiting_action() {
    let (s, writer) = service();
    let key = Key::new("garden", &check().r#type, "daily");
    let start = || {
        let (_, result) = s
            .store
            .ask_with_result(
                key.clone(),
                b"requester: gardener\npermissions: x:garden\n".to_vec(),
            )
            .unwrap();
        s.store
            .create(writer, result, b"phase: running\n".to_vec())
            .unwrap()
    };
    let answer = start();
    let call = request::<()>(Some(OnBehalf::Intent(key.clone())), None);
    let finished = s.application(&call).unwrap();
    let reused = s.application(&call).unwrap();
    s.store
        .update(
            writer,
            &answer.key,
            answer.version,
            b"phase: done\n".to_vec(),
        )
        .unwrap();
    stale(&s, finished);
    s.store.expire(Some(&key));
    start();
    stale(&s, reused);
    assert!(reserve(s.application(&call).unwrap()).is_ok());
}

/// Vary both sources independently. The same name and even the same
/// permission can survive an edit. The old decision must not survive it.
#[tokio::test]
async fn reservation_cases() {
    use std::fmt::Write;
    let mut table = String::from("case\twaiting\tfresh\n");
    for case in 0u8..64 {
        let bit = |i: u8| case & (1 << i) != 0;
        let right = |i| {
            if bit(i) {
                "x:garden.Vent"
            } else {
                "x:garden.Light"
            }
        };
        let (s, _) = service();
        let (issuer, source, version) = issue(&s);
        let change_grant = |version, name, permission| {
            s.store
                .update(
                    issuer,
                    &source,
                    version,
                    format!("requester: {name}\npermissions: {permission}\n").into_bytes(),
                )
                .unwrap()
                .version
        };
        let previous = change_grant(version, "first", right(0));
        let agent = Key::of("garden.Agent.v1.configuration", "watch");
        let kind = agent.collection();
        s.store
            .claim_intent(
                s.store.writer(),
                std::slice::from_ref(&kind),
                None,
                "description: An assistant.\n",
            )
            .unwrap();
        let configure = |name, permission| {
            s.store
                .write_intents(
                    std::slice::from_ref(&kind),
                    &[(
                        agent.clone(),
                        format!("description: {name}\npermissions:\n  - {permission}\n")
                            .into_bytes(),
                    )],
                )
                .unwrap();
        };
        configure("first", right(1));
        let call = request::<()>(Some(OnBehalf::Grant("visit".into())), Some(&agent));
        let waiting = s.application(&call).unwrap();

        if bit(2) {
            change_grant(previous, "replacement", right(4));
        }
        if bit(3) {
            configure("replacement", right(5));
        }
        let fresh = s.application(&call).unwrap();
        let attempt = |pending: Application, number| match pending.reserve(
            &check(),
            1,
            number,
            Value::Map(Vec::new()),
        ) {
            Ok(_) => true,
            Err(Error::Denied(_)) => false,
            Err(other) => panic!("unexpected reservation failure in {case}: {other}"),
        };
        let first = attempt(waiting, 1);
        let next = attempt(fresh, 2);
        assert_eq!(first, bit(0) && bit(1) && !bit(2) && !bit(3));
        assert_eq!(
            next,
            bit(if bit(2) { 4 } else { 0 }) && bit(if bit(3) { 5 } else { 1 })
        );
        assert_eq!(
            s.store.list(&check()).len(),
            usize::from(first) + usize::from(next)
        );
        writeln!(table, "{case}\t{first}\t{next}").unwrap();
    }
    if let Some(path) = std::env::var_os("RESERVATION_OUT") {
        std::fs::write(path, table).unwrap();
    }
}

#[tokio::test]
async fn only_the_live_transition_can_close_the_gate() {
    use protocol::upgrade::lifecycle::Phase;
    for withdraw in [true, false] {
        let (s, writer) = service();
        let _grant = issue(&s);
        let call = request::<()>(Some(OnBehalf::Grant("visit".into())), None);
        let start = || {
            s.application(&call).unwrap().reserve_for(
                &check(),
                1,
                1,
                Value::Map(vec![]),
                Some(|_| true),
            )
        };
        assert_eq!(s.store.lifecycle(), Phase::Serving);
        let receipt = start().unwrap();
        assert_eq!(s.store.lifecycle(), Phase::Preparing);
        assert!(matches!(start(), Err(Error::Denied(_))));
        assert!(matches!(
            reserve(s.application(&call).unwrap()),
            Err(Error::Denied(_))
        ));
        s.store
            .create(writer, receipt.result.clone(), b"phase: running\n".to_vec())
            .unwrap();
        assert_eq!(s.store.lifecycle(), Phase::Quiescing);
        if withdraw {
            s.store.expire(Some(receipt.request()));
            // Reusing both addresses through a different admission must
            // never revive the withdrawn transition.
            let (_, result) = s
                .store
                .ask_with_result(receipt.request().clone(), b"requester: second\n".to_vec())
                .unwrap();
            s.store
                .create(writer, result, b"phase: running\n".to_vec())
                .unwrap();
        } else {
            s.store.release(writer);
        }
        assert_eq!(s.store.lifecycle(), Phase::Serving);
    }
}
