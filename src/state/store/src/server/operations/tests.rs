// SPDX-License-Identifier: MPL-2.0

//! Use real Unix credentials for both roles. Only the service's trusted
//! assignments change between the local and relayed cases.
use super::*;
use crate::server::{self, Base, Caller, Intake, Node, Receiving, Release};
use crate::{Collection, Verdict, configuration::Role};
use tonic::transport::server::Connected;

struct Fixture;

impl Intake for Fixture {
    fn apply(&self, _: &str, _: Option<&Base>, _: &Caller) -> (bool, Vec<Verdict>) {
        unreachable!()
    }

    fn config(&self, scope: EditScope<'_>) -> String {
        assert_eq!(scope.namespace(), Some("garden"));
        assert_eq!(scope.records().len(), 1);
        String::from_utf8(scope.records()[0].spec.clone()).unwrap()
    }
}

impl Attestor for Fixture {
    fn attest(&self, _: &[u8], _: &[u8]) -> Result<crate::api::trust::Evidence, String> {
        Ok(Default::default())
    }
}

impl Upgrade for Fixture {
    fn begin(&self, _: Release) -> Result<Box<dyn Receiving<crate::upload::Published>>, String> {
        unreachable!()
    }
}

impl Install for Fixture {
    fn check(&self, disk: &str, _: bool) -> Result<String, String> {
        Ok(disk.to_owned())
    }

    fn begin(
        &self,
        _: Release,
        _: &[u8],
        _: &[u8],
        _: &str,
        _: Option<u64>,
        _: bool,
    ) -> Result<Box<dyn Receiving>, String> {
        unreachable!()
    }
}

fn request<T>(body: T) -> Request<T> {
    let (stream, _other) = tokio::net::UnixStream::pair().unwrap();
    let mut request = Request::new(body);
    request.extensions_mut().insert(stream.connect_info());
    request
}

fn service(uid: u32, permissions: &[&str]) -> Service {
    let grants = permissions.iter().map(|s| (*s).to_owned()).collect();
    Service {
        node: Node {
            permissions: Some([(uid, grants)].into()),
            intake: Some(Arc::new(Fixture)),
            logs: Some("logs".into()),
            attestor: Some(Arc::new(Fixture)),
            upgrade: Some(Arc::new(Fixture)),
            install: Some(Arc::new(Fixture)),
            ..Node::default()
        },
        store: Store::new().into(),
        writers: Arc::new(crate::writer::Endpoint::Production(
            crate::server::Peers::fixture([uid, uid.wrapping_add(1)]),
        )),
    }
}

#[tokio::test]
async fn an_edit_is_the_same_snapshot_for_a_local_and_a_forwarded_writer() {
    let mut call = request(config_api::ReadRequest {
        namespace: Some("garden".into()),
    });
    let uid = server::caller(&call).unwrap();
    let mut s = service(uid, &["w:garden.Vent"]);
    for ns in ["garden", "garden.other"] {
        let writer = s.store.writer();
        let verdict = s.store.configuration().address(ns, Role::Verdict);
        s.store
            .claim_described(
                writer,
                &[Collection::new(ns, &verdict)],
                "description: a verdict\n",
            )
            .unwrap();
        let key = Key::new(ns, &format!("{ns}.Vent.v1.configuration"), "west");
        s.store
            .claim_intent(
                writer,
                &[key.collection()],
                None,
                "description: a setting\n",
            )
            .unwrap();
        let spec = format!("scope: {ns}\n").into_bytes();
        s.store
            .write_intents(&[key.collection()], &[(key, spec)])
            .unwrap();
    }
    let direct = s.edit_document(&call).unwrap();
    assert_eq!(direct, "scope: garden\n");
    call.get_mut().namespace = None;
    assert!(s.edit_document(&call).is_err());
    call.get_mut().namespace = Some("garden.other".into());
    assert!(s.edit_document(&call).is_err());
    call.get_mut().namespace = Some("garden".into());
    server::forward_read(&mut call, &["r".into()], Some(&["w:garden.Vent".into()])).unwrap();
    assert!(
        s.edit_document(&call).is_err(),
        "a local caller cannot forward a grant"
    );
    s.node.api = Some(uid);
    // The member can edit one kind. That gives it an implicit read of
    // this namespace. The program's own grant must cover that scope too.
    server::forward_read(
        &mut call,
        &["w:garden.Vent".into()],
        Some(&["w:garden".into()]),
    )
    .unwrap();
    let relayed = s.edit_document(&call).unwrap();
    assert_eq!(relayed, direct);
    assert_eq!(crate::parent(&relayed), crate::parent(&direct));
    for (member, program) in [
        ("w:garden", "w:garden.other"),
        ("r:garden.other", "r:garden"),
    ] {
        server::forward_read(&mut call, &[member.into()], Some(&[program.into()])).unwrap();
        assert!(s.edit_document(&call).is_err());
    }
}

#[tokio::test]
async fn a_handler_and_an_owners_identity_do_not_imply_a_service_grant() {
    let mut call = request(());
    let uid = server::caller(&call).unwrap();
    for (grant, expected) in [
        ("r:node.Log", [true, false, false]),
        ("r:node.Attestation", [false, true, false]),
        ("r:boot.Upgrade", [false, false, false]),
        ("x:boot.Upgrade", [false, false, true]),
    ] {
        let mut s = service(uid, &[grant]);
        let allowed = |s: &Service, request: &Request<()>| {
            [
                s.logs_for(request).is_ok(),
                s.attestor_for(request).is_ok(),
                s.upgrade_for(request).is_ok(),
            ]
        };
        assert_eq!(allowed(&s, &call), expected);
        assert!(s.install_for(&call).is_err());
        s.node.api = Some(uid);
        assert_eq!(allowed(&s, &call), [false; 3], "missing authority");
        server::forward_read(&mut call, &[grant.into()], Some(&[pki::ALL.into()])).unwrap();
        assert_eq!(allowed(&s, &call), expected);
        server::forward_read(&mut call, &[pki::ALL.into()], Some(&[])).unwrap();
        assert_eq!(allowed(&s, &call), [false; 3]);
        call.metadata_mut().remove(server::PROGRAM_READS);
        assert_eq!(allowed(&s, &call), [false; 3]);
        call = request(());
    }
}

#[tokio::test]
async fn a_reissued_voucher_cannot_finish_a_previous_call() {
    let mut call = request(());
    let uid = server::caller(&call).unwrap();
    let s = service(uid, &[pki::ALL]);
    let issuer = s.store.writer();
    let key = Key::new("api", server::GRANT, "call");
    s.store
        .claim_described(issuer, &[key.collection()], "description: a grant\n")
        .unwrap();
    let spec = b"requester: gardener\npermissions: r:node.Log,x:boot.Upgrade\n".to_vec();
    let grant = s.store.create(issuer, key.clone(), spec.clone()).unwrap();
    call.metadata_mut()
        .insert(server::ON_BEHALF, "grant:call".parse().unwrap());
    let logs = s.logs_for(&call).unwrap();
    let upload = s.upgrade_for(&call).unwrap();
    assert!(s.attestor_for(&call).is_err());
    assert!(logs.get().is_ok() && upload.get().is_ok());
    s.store
        .update(
            issuer,
            &key,
            grant.version,
            b"requester: other\npermissions: rwx\n".to_vec(),
        )
        .unwrap();
    assert!(logs.get().is_err() && upload.get().is_err());
    assert!(s.logs_for(&call).is_ok() && s.upgrade_for(&call).is_ok());
}

#[tokio::test]
async fn install_follows_the_same_listener_across_progress_but_not_across_replacement() {
    let mut call = request(());
    let uid = server::caller(&call).unwrap();
    let mut s = service(uid, &[pki::ALL]);
    let marker = installer();
    let saved = Key::new("config", "config.Saved.v1.state", "default");
    let restorer = uid.wrapping_add(1);
    let config = s.store.connect(&s.writers, Some(restorer)).unwrap();
    s.store
        .claim_described(
            config,
            &[saved.collection()],
            "description: saved settings\n",
        )
        .unwrap();
    let writer = s.store.connect(&s.writers, Some(uid)).unwrap();
    let publish = |writer| {
        s.store
            .claim_described(
                writer,
                &[marker.collection()],
                "description: install progress\n",
            )
            .unwrap();
        s.store
            .create(writer, marker.clone(), b"received: 0\n".to_vec())
            .unwrap()
    };
    let progress = publish(writer);
    assert!(s.upgrade_for(&call).is_err());
    assert!(s.install_for(&call).is_err());
    s.node.api = Some(uid);
    assert!(s.install_for(&call).is_err());
    let status = s
        .store
        .create(config, saved.clone(), b"why: no saved settings\n".to_vec())
        .unwrap();
    s.node.restorer = Some(uid);
    assert!(
        s.install_for(&call).is_err(),
        "a report from the wrong writer"
    );
    s.node.restorer = Some(restorer);
    let pending = s.install_for(&call).unwrap();
    s.store
        .update(
            writer,
            &marker,
            progress.version,
            b"received: 128\n".to_vec(),
        )
        .unwrap();
    assert_eq!(pending.get().unwrap().check("disk", false).unwrap(), "disk");
    s.store.release(writer);
    let next = s.store.connect(&s.writers, Some(uid)).unwrap();
    publish(next);
    assert!(pending.get().is_err());
    let fresh = s.install_for(&call).unwrap();
    s.store
        .update(config, &saved, status.version, b"loaded: true\n".to_vec())
        .unwrap();
    assert!(fresh.get().is_err() && s.install_for(&call).is_err());
    s.store.release(next);
    server::forward_read(&mut call, &["x:boot.Upgrade".into()], None).unwrap();
    assert!(s.upgrade_for(&call).is_ok());
}
