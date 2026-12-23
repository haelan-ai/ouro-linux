// SPDX-License-Identifier: MPL-2.0

//! Exercise the transport adapters with both honest and contradictory replies.
use super::*;
use crate::{Collection, Key, Phase, Record, api::store as wire, request::Binding};
use protocol::request::Stage;
use std::fmt::Write;

const CHECK: &str = "garden.Vent.v1.check";

fn binding() -> Binding {
    Binding {
        request: Collection::new("garden", CHECK),
        result: Collection::new("garden", "garden.Vent.v1.result"),
    }
}

fn delivered(code: usize, pending: bool) -> Result<Decision<Acceptance, Vec<Verdict>>> {
    if matches!(code, 1 | 2) {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "lost reply").into());
    }
    // An ordinary configuration acceptance can have no request ID.
    // Exercise that case with the original batch decoder below.
    let peer = super::super::connection::Peer::Socket("lab".into());
    let link = protocol::client::connection::Connection::verify(&peer, &None, Some((&peer, &None)))
        .unwrap();
    Acceptance::check(
        &binding(),
        &link,
        config_api::Applied {
            receipt: (code == 6).then(|| {
                observation("waiting", binding().key("1"))
                    .reservation
                    .unwrap()
            }),
            committed: code >= 5,
            awaiting_publication: pending,
            verdicts: if matches!(code, 4 | 6 | 7) {
                vec![config_api::Verdict {
                    document: format!("{CHECK}/1"),
                    rejection: (code != 6).then(|| "refused".into()),
                }]
            } else {
                vec![]
            },
        },
    )
}

fn observation(stage: &str, key: Key) -> wire::Observation {
    let record = matches!(stage, "running" | "acknowledged" | "failed" | "done").then(|| {
        Record {
            key: key.clone(),
            version: 1,
            phase: Phase::Active,
            spec: format!("phase: {stage}\n").into_bytes(),
            finalizers: vec![],
        }
        .into()
    });
    wire::Observation {
        reservation: Some(wire::Reservation {
            request: Some(Key::new("garden", CHECK, "1").into()),
            result: Some(key.into()),
            engine: vec![1; 16],
            admission: vec![2; 16],
        }),
        stage: stage.into(),
        record,
    }
}

#[test]
fn mismatched_or_incomplete_observations_are_protocol_errors() {
    let binding = binding();
    let receipt = delivered(6, false).unwrap().into_result().unwrap().receipt;
    let reported = |stage| observation(stage, binding.key("1"));
    assert!(
        receipt
            .decode(wire::Observation::default())
            .unwrap()
            .is_none()
    );
    let mut wrong = reported("done");
    wrong.reservation.as_mut().unwrap().request = None;
    let mut previous = reported("done");
    previous.reservation.as_mut().unwrap().engine[0] ^= 1;
    let mut reused = reported("done");
    reused.reservation.as_mut().unwrap().admission[0] ^= 1;
    let mut forged = reported("done");
    forged.record = reported("failed").record;
    let mut foreign = reported("done");
    foreign.record = observation("done", binding.key("2")).record;
    let mut absent = reported("done");
    absent.record = None;
    let mut extra = reported("expired");
    extra.record = reported("done").record;
    for malformed in [
        wrong,
        previous,
        reused,
        forged,
        foreign,
        absent,
        extra,
        reported("maybe"),
        observation("done", binding.key("2")),
    ] {
        assert!(receipt.decode(malformed).is_err());
    }
}

#[test]
fn submission_cases() {
    let binding = binding();
    let mut rows = String::from("mask\tsends\tdecision\tstage\n");
    let labels = [
        "-",
        "waiting",
        "running",
        "acknowledged",
        "done",
        "failed",
        "closed",
        "expired",
    ];
    for mask in 0usize..1024 {
        let code = mask & 7;
        let prepared = (code != 0)
            .then_some(code)
            .ok_or_else(|| Error::Io(io::Error::other("bad metadata")));
        let mut sends = 0;
        let answer = submission::submit(prepared, |code| {
            sends += 1;
            if code == 5 {
                return decode(config_api::Applied {
                    awaiting_publication: mask & 512 != 0,
                    committed: true,
                    ..Default::default()
                })
                .map(|decision| match decision {
                    Decision::Accepted(_) => Decision::Accepted(None),
                    Decision::AwaitingPublication(_) => Decision::AwaitingPublication(None),
                    Decision::Refused(rows) => Decision::Refused(rows),
                });
            }
            delivered(code, mask & 512 != 0).map(|decision| match decision {
                Decision::Accepted(accepted) => Decision::Accepted(Some(accepted.receipt)),
                Decision::AwaitingPublication(accepted) => {
                    Decision::AwaitingPublication(Some(accepted.receipt))
                }
                Decision::Refused(rows) => Decision::Refused(rows),
            })
        });
        let decision = match &answer {
            Err(Failure::NotSent(_)) => "not-sent",
            Err(Failure::Unknown(_)) => "unknown",
            Ok(Decision::Refused(_)) => "refused",
            Ok(Decision::Accepted(_)) => "accepted",
            Ok(Decision::AwaitingPublication(_)) => "pending",
        };
        let receipt = answer
            .ok()
            .and_then(|decision| decision.into_result().ok())
            .flatten();
        let stage = receipt.and_then(|receipt| {
            let actual = if mask & 8 != 0 {
                binding.key("1")
            } else {
                Key::new("garden", "garden.Pump.v1.result", "1")
            };
            let shown = submission::observe(
                receipt.result(),
                &actual,
                mask & 16 != 0,
                mask & 32 != 0,
                Stage::from_label(labels[mask >> 6 & 7]),
            );
            let reply = shown
                .map(|stage| observation(stage.label(), actual))
                .unwrap_or_default();
            receipt.decode(reply).unwrap().map(|seen| seen.stage)
        });
        writeln!(
            rows,
            "{mask}\t{sends}\t{decision}\t{}",
            stage.map_or("-", Stage::label)
        )
        .unwrap();
    }
    assert_eq!(rows.lines().count(), 1025);
    assert!(rows.contains("1\taccepted\tdone"));
    assert!(rows.contains("1\tpending\tdone"));
    // The upper half delays publication. It can invalidate contradictory
    // replies, but can never make a different outcome visible.
    let stages = || {
        rows.lines()
            .skip(1)
            .map(|row| row.rsplit('\t').next().unwrap())
    };
    assert!(stages().take(512).eq(stages().skip(512)));
    if let Some(path) = std::env::var_os("SUBMISSION_OUT") {
        std::fs::write(path, rows).unwrap();
    }
}

#[test]
fn a_verdict_without_its_exact_reservation_cannot_make_a_receipt() {
    let transport = super::super::connection::Transport::Socket("garden".into());
    let link = transport.checked(None).unwrap();
    let binding = binding();
    let issued = observation("waiting", binding.key("1"))
        .reservation
        .unwrap();
    let accepted = config_api::Applied {
        committed: true,
        verdicts: vec![config_api::Verdict {
            document: format!("{CHECK}/1"),
            rejection: None,
        }],
        receipt: Some(issued.clone()),
        awaiting_publication: false,
    };
    let check = |reply| Acceptance::check(&binding, &link, reply);
    assert!(matches!(check(accepted.clone()), Ok(Decision::Accepted(_))));
    let pending = config_api::Applied {
        awaiting_publication: true,
        ..accepted.clone()
    };
    assert!(matches!(
        check(pending.clone()),
        Ok(Decision::AwaitingPublication(_))
    ));
    assert!(
        check(config_api::Applied {
            receipt: None,
            ..pending.clone()
        })
        .is_err()
    );
    assert!(
        decode(config_api::Applied {
            committed: false,
            receipt: None,
            ..pending.clone()
        })
        .is_err()
    );
    let legacy = report(Ok(decode(pending).unwrap())).unwrap_err();
    assert!(legacy.to_string().contains(PENDING));
    let mut wrong = binding.clone();
    wrong.result = Collection::new("garden", "garden.Other.v1.result");
    assert!(Acceptance::check(&wrong, &link, accepted.clone()).is_err());
    let mut denied = accepted.clone();
    denied.committed = false;
    assert!(check(denied).is_err());
    for receipt in [
        None,
        Some(wire::Reservation {
            engine: vec![0; 16],
            ..issued.clone()
        }),
        Some(wire::Reservation {
            admission: vec![1; 15],
            ..issued.clone()
        }),
        Some(wire::Reservation {
            request: None,
            ..issued.clone()
        }),
        Some(wire::Reservation {
            result: Some(binding.key("2").into()),
            ..issued.clone()
        }),
    ] {
        assert!(
            check(config_api::Applied {
                receipt,
                ..accepted.clone()
            })
            .is_err()
        );
    }
}

#[test]
fn a_socket_rechecks_the_result_address_and_both_identities() {
    use std::{os::unix::net::UnixListener, sync::Arc, time::Duration};
    let path = std::env::temp_dir().join(format!("store-{}-reservation.sock", std::process::id()));
    let listener = UnixListener::bind(&path).unwrap();
    let store = Arc::new(crate::Store::new());
    let binding = binding();
    let writer = store.writer();
    store
        .claim_intent(
            writer,
            std::slice::from_ref(&binding.request),
            Some(Duration::from_secs(60)),
            &format!(
                "description: inspect a vent.\nresult: {}\n",
                binding.result.r#type
            ),
        )
        .unwrap();
    store
        .claim_described(
            writer,
            std::slice::from_ref(&binding.result),
            "description: inspection report.\n",
        )
        .unwrap();
    let key = Key::new("garden", CHECK, "1");
    let (_, issued) = store.ask_reserved(key, vec![]).unwrap();
    store
        .create(writer, binding.key("1"), b"phase: done\n".to_vec())
        .unwrap();
    std::thread::spawn(move || crate::server::serve(store, listener));

    // Exercise the raw RPCs as a peer could. Even a client that bypasses
    // the Rust receipt constructor cannot change which work it follows.
    let client = Client::connect(&path).unwrap();
    let query = |receipt: wire::Reservation| {
        let mut service = client.store.clone();
        let input = receipt.clone();
        let answer = client
            .call(async move { service.outcome(input).await })
            .unwrap();
        let mut service = client.store.clone();
        let report = client
            .call(async move { service.report(receipt).await })
            .unwrap();
        (answer, report)
    };
    let exact = wire::Reservation::from(issued);
    let (status, report) = query(exact.clone());
    assert_eq!(status.stage, "done");
    assert!(report.record.is_some());
    assert_eq!(report.record, status.record);
    let mut wrong = exact.clone();
    wrong.result = Some(Key::new("garden", "garden.Other.v1.result", "1").into());
    let mut reused = exact.clone();
    reused.admission[0] ^= 1;
    let mut replaced = exact.clone();
    replaced.engine[0] ^= 1;
    for stale in [wrong, reused, replaced] {
        assert_eq!(
            query(stale),
            (wire::Observation::default(), wire::Found::default())
        );
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn legacy_signing_requires_the_original_parent() {
    let expected = crate::parent("before");
    assert_eq!(
        legacy_parent(Some(&expected), "before".into()).unwrap(),
        "before"
    );
    assert!(legacy_parent(Some(&expected), "newer".into()).is_err());
    assert_eq!(legacy_parent(None, "current".into()).unwrap(), "current");
}
