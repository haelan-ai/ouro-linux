// SPDX-License-Identifier: MPL-2.0

use super::*;

mod socket;

const ID: &str = "100.7.0123456789abcdef0123456789abcdef";
const BOOT_ID: &str = "first";

fn row(namespace: &str, kind: &str, id: &str, spec: &str) -> Record {
    Record {
        key: Key::new(namespace, kind, id),
        version: 1,
        spec: spec.as_bytes().to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    }
}

fn reboot() -> Record {
    row(
        "node",
        "node.Reboot.v1.result",
        ID,
        "phase: running\nrequester: admin\n",
    )
}

fn pending_marker(record: &Record, attempt: u8) -> Handoff {
    let (key, written) = marker(record, BOOT_ID, Hash([attempt; 32])).unwrap();
    Handoff::pending(&key, &written.to_bytes(), BOOT_ID).unwrap()
}

#[test]
fn every_operation_needs_its_own_live_record_and_attempt() {
    let original = reboot();
    let expected = pending_marker(&original, 1);
    let old = expected.receipt(5, Hash([2; 32])).to_bytes();
    let mut rows = vec![
        row(
            "node",
            "node.Shutdown.v1.result",
            ID,
            "phase: running\nrequester: admin\n",
        ),
        row(
            "boot",
            "boot.SecureBoot.v1.result",
            ID,
            "phase: staged\nrequester: admin\n",
        ),
        row(
            "boot",
            "boot.SecureBoot.v1.state",
            "held",
            "phase: written\nvariable: db\n",
        ),
    ];
    let mut next = original.clone();
    next.version += 1;
    rows.push(next);
    let mut changed = original.clone();
    changed.spec.extend_from_slice(b"reason: other\n");
    rows.push(changed);
    let mut other = original.clone();
    other.key.id = ID.replace("0123", "1123");
    rows.push(other);
    assert!(current(&original, Some(&original)));
    assert!(!current(&original, None));
    for row in rows {
        let different = pending_marker(&row, 1);
        assert!(!current(&original, Some(&row)));
        assert!(different.evidence(&expected.key(), &old).is_none());
        let repeated = pending_marker(&row, 2);
        assert_ne!(repeated.key(), different.key());
    }
    let (key, written) = marker(&original, BOOT_ID, Hash([1; 32])).unwrap();
    assert!(Handoff::pending(&key, &written.to_bytes(), "next").is_none());
    assert!(Handoff::pending(&key, &written.to_bytes(), "").is_none());
    let mut deleting = original.clone();
    deleting.phase = Phase::Deleting;
    assert!(!current(&original, Some(&deleting)));
    assert!(marker(&deleting, BOOT_ID, Hash([1; 32])).is_err());
}

#[test]
fn an_early_marker_waits_for_the_matching_application() {
    let handoff = pending_marker(&reboot(), 1);
    let mut admissions = Admissions::default();
    assert!(!admissions.admits(&handoff));
    let accepted = format!("requester: admin\nintent: node.Reboot.v1.action/{ID}\n");
    admissions.remember(6, &Read::of(accepted.as_bytes()));
    assert!(!admissions.admits(&handoff));
    for bad in [
        accepted.replace("0123", "1111"),
        accepted.replace("admin", "other"),
        accepted.replace("Reboot", "Shutdown"),
        "signer: admin\n".to_owned(),
    ] {
        admissions.remember(7, &Read::of(bad.as_bytes()));
        assert!(!admissions.admits(&handoff));
    }
    admissions.remember(7, &Read::of(accepted.as_bytes()));
    assert!(admissions.admits(&handoff));
    for n in 8..=(7 + crate::intake::KEPT) {
        admissions.remember(n, &Read::of(b"requester: someone\n"));
    }
    assert!(!admissions.admits(&handoff));
}

#[test]
fn an_envelope_has_a_signed_publication_before_dispatch() {
    let mut staged = reboot();
    staged.spec = b"phase: running\nrequester: envelope e serial 4, signed by org\n".to_vec();
    let handoff = pending_marker(&staged, 1);
    let mut admissions = Admissions::default();
    admissions.remember(7, &Read::of(b"signer: another\n"));
    assert!(!admissions.admits(&handoff));
    admissions.remember(7, &Read::of(b"signer: org\n"));
    assert!(admissions.admits(&handoff));
}

#[test]
fn a_stale_missing_or_set_aside_checkpoint_cannot_release_a_request() {
    let request = pending_marker(&reboot(), 1);
    let index = Hash([3; 32]);
    let receipt = Record {
        key: request.key(),
        spec: request.receipt(7, index).to_bytes(),
        ..reboot()
    };
    let (key, expected) = request.evidence(&receipt.key, &receipt.spec).unwrap();
    let mut change = Record { key, ..reboot() };
    let valid = format!("checkpointed: {index}\n");
    for bad in [
        String::new(),
        format!("checkpointed: {}\n", Hash([4; 32])),
        format!("{valid}set-aside: yes\n"),
    ] {
        change.spec = bad.into_bytes();
        assert!(!confirms(&receipt, &change, expected));
    }
    change.spec = valid.into_bytes();
    assert!(confirms(&receipt, &change, expected));
    change.phase = Phase::Deleting;
    assert!(!confirms(&receipt, &change, expected));
}

#[test]
fn a_rollback_receipt_binds_the_slot_the_boot_and_the_recorded_diagnosis() {
    let key = Key::of("boot.Try.v1.state", "B");
    let body = "phase: went-back\nwhy: missing program\nlast-seen: 10\n";
    let saved = Handoff::pending(&key, body.as_bytes(), BOOT_ID).unwrap();
    let old = saved.receipt(7, Hash([3; 32])).to_bytes();
    let other = Key::of("boot.Try.v1.state", "A");
    for different in [
        Handoff::pending(&key, body.as_bytes(), "next"),
        Handoff::pending(&other, body.as_bytes(), BOOT_ID),
        Handoff::pending(
            &key,
            body.replace("program", "extension").as_bytes(),
            BOOT_ID,
        ),
    ] {
        assert!(different.unwrap().evidence(&saved.key(), &old).is_none());
    }
    assert!(Handoff::pending(&key, b"phase: trying\nlast-seen: 10\n", BOOT_ID).is_none());
}

#[test]
fn only_the_installers_own_completed_reboot_uses_the_new_disk() {
    let message = format!("generation: 0\nloaded: false\nwhy: {}\n", crate::EMPTY);
    let saved = row(crate::NAMESPACE, crate::SAVED, crate::ONLY, &message);
    let mut result = row(
        "install",
        "install.Install.v1.state",
        "default",
        "phase: done\n",
    );
    let app = Application::new("node.Reboot.v1.action", ID, "user 42 on the node").unwrap();
    assert!(installed(&saved, &app, 42, &result));
    assert!(!installed(&saved, &app, 43, &result));
    let shutdown = Application::new("node.Shutdown.v1.action", ID, &app.requester).unwrap();
    assert!(!installed(&saved, &shutdown, 42, &result));
    for bad in [
        "",
        "generation: 1\nloaded: false\n",
        &message.replace("0", "1"),
        &message.replace("false", "true"),
        &message.replace(crate::EMPTY, "refused"),
    ] {
        let other = row(crate::NAMESPACE, crate::SAVED, crate::ONLY, bad);
        assert!(!installed(&other, &app, 42, &result));
    }
    result.spec = b"phase: writing\n".to_vec();
    assert!(!installed(&saved, &app, 42, &result));
}

#[test]
fn live_media_requires_a_positive_storage_observation() {
    let body = format!("loaded: false\nwhy: {}\n", crate::NO_PARTITION);
    let mut saved = row(crate::NAMESPACE, crate::SAVED, crate::ONLY, &body);
    assert!(live_media(&saved));
    for bad in ["", "loaded: false\n", "loaded: false\nwhy: damaged\n"] {
        saved.spec = bad.as_bytes().to_vec();
        assert!(!live_media(&saved));
    }
    saved.spec = body.into_bytes();
    saved.phase = Phase::Deleting;
    assert!(!live_media(&saved));
}
