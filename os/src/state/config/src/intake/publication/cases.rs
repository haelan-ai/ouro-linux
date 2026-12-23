// SPDX-License-Identifier: MPL-2.0

//! Use real store writes and collisions to reproduce each delivery schedule
//! from the portable stream and the proof. Only the decisions are supplied.
use super::*;
use std::fmt::Write;

fn entry(caller: &str) -> store::Written {
    APPLIED_RECORD.write_sections(
        &[(
            crate::field!(APPLIED_RECORD, "requester"),
            caller.to_owned(),
        )],
        None,
        vec![],
    )
}

// The reserved address is unavailable for the duration of just this
// attempt. The existing value must never count as our acknowledgment.
fn attempt(intake: &Intake, key: &Key, available: bool, deliver: impl FnOnce() -> bool) -> bool {
    if available {
        assert!(deliver());
        return true;
    }
    let collision = intake
        .store
        .create(intake.writer, key.clone(), entry("occupied"))
        .unwrap();
    assert!(!deliver());
    intake
        .store
        .delete(intake.writer, key, collision.version)
        .unwrap();
    false
}

#[test]
fn publication_cases() {
    let mut output = String::from("case\tadmitted\tvisible\twaiting\n");
    for case in 0u8..64 {
        let bit = |index: u8| case & (1 << index) != 0;
        let store = Arc::new(Store::new());
        let intake = prepared(Arc::clone(&store), Duration::from_secs(5)).unwrap();
        let key = |id: u64| {
            Key::new(
                NAMESPACE,
                store.configuration().name(Role::Applied),
                &id.to_string(),
            )
        };
        let mut stream = Stream::default();
        let mut admitted = 0;
        let mut pending = None;
        for (index, accept, available) in [(1, bit(0), bit(1)), (2, bit(3), bit(4))] {
            if let Some(previous) = pending {
                if !attempt(&intake, &key(previous), bit(2), || {
                    intake.deliver(&mut stream)
                }) {
                    assert!(matches!(stream.begin(), Err(Blocked::Pending)));
                    break;
                }
                pending = None;
            }
            let turn = intake.begin(&mut stream).unwrap();
            assert_eq!(turn.number(), index);
            if accept {
                admitted = admitted * 10 + index;
                if !attempt(&intake, &key(index), available, || {
                    intake.deliver(turn.record(entry(&index.to_string()), None))
                }) {
                    pending = Some(index);
                }
            }
        }
        let waiting = pending
            .is_some_and(|id| !attempt(&intake, &key(id), bit(5), || intake.deliver(&mut stream)));
        let mut visible = 0;
        for id in [1, 2] {
            if let Some(record) = store.get(&key(id)) {
                assert_eq!(
                    store::Read::of(&record.spec).get("requester"),
                    Some(id.to_string().as_str())
                );
                visible = visible * 10 + id;
            }
        }
        assert_eq!(
            if waiting {
                visible * 10 + pending.unwrap()
            } else {
                visible
            },
            admitted
        );
        writeln!(output, "{case}\t{admitted}\t{visible}\t{waiting}").unwrap();
    }
    if let Some(path) = std::env::var_os("PUBLICATION_OUT") {
        std::fs::write(path, output).unwrap();
    }
}
