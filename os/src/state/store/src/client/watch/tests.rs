// SPDX-License-Identifier: MPL-2.0

//! Feed the actual transport decoder synthetic replies, including ones
//! a well-behaved service will never produce.
use super::*;
use crate::{Key, Phase};
use std::fmt::Write;

type Reply = io::Result<Result<Option<store_api::Event>, Status>>;

fn tray(id: &str) -> Record {
    Record {
        key: Key::of("garden.Tray.v1.state", id),
        version: 1,
        phase: Phase::Active,
        spec: b"level: 1\n".to_vec(),
        finalizers: vec![],
    }
}

fn part(id: &str, last: bool) -> store_api::Event {
    store_api::Event {
        event: Some(store_api::event::Event::SnapshotPart(
            store_api::SnapshotPart {
                records: vec![tray(id).into()],
                last,
            },
        )),
        initial_conditions: None,
    }
}

fn message(wire: store_api::Event) -> Reply {
    Ok(Ok(Some(wire)))
}

fn input(code: u32, id: &str) -> Reply {
    match code {
        0 => message(Event::Snapshot(vec![]).into()),
        1 => message(Event::Snapshot(vec![tray(id)]).into()),
        2 | 3 => message(part(id, code == 3)),
        4 => message(Event::Updated(tray(id)).into()),
        5 => Err(io::ErrorKind::TimedOut.into()),
        6 => Ok(Ok(None)),
        _ => {
            let mut row = tray(id);
            row.key = crate::Key::new(row.key.namespace(), "garden.Pot.v1.state", &row.key.id);
            message(Event::Snapshot(vec![row]).into())
        }
    }
}

/// The low three bits choose the first message. Successive letters
/// identify each row, so dropping or exchanging parts changes the table.
#[test]
fn watch_cases() {
    let mut output = String::from("mask\tfirst\tsecond\tthird\tfourth\n");
    for mask in 0..4096u32 {
        let mut stream = Stream::new(Some(tray("a").key.collection()));
        write!(output, "{mask}").unwrap();
        for (i, id) in ["a", "b", "c", "d"].into_iter().enumerate() {
            output.push('\t');
            match receive(&mut stream, input((mask >> (3 * i)) & 7, id)) {
                Ok(Step::Buffered) => output.push('-'),
                Ok(Step::TimedOut) => output.push('t'),
                Ok(Step::Ready(Event::Snapshot(rows))) => {
                    output.push('s');
                    for row in rows {
                        output.push_str(&row.key.id);
                    }
                }
                Ok(Step::Ready(Event::Updated(row))) => {
                    output.push('u');
                    output.push_str(&row.key.id);
                }
                Ok(_) => panic!("unexpected event"),
                Err(_) => output.push('x'),
            }
        }
        output.push('\n');
    }
    assert!(output.contains("\n2282\t-\tt\tsac\tud\n"));
    if let Some(file) = std::env::var_os("WATCH_OUT") {
        std::fs::write(file, output).unwrap();
    }
}

#[test]
fn only_the_local_timer_can_resume_the_opening() {
    let mut stream = Stream::new(None);
    assert_eq!(receive(&mut stream, input(2, "a")).unwrap(), Step::Buffered);
    assert_eq!(receive(&mut stream, input(5, "b")).unwrap(), Step::TimedOut);
    let server = Ok(Err(Status::deadline_exceeded("peer stopped")));
    assert_eq!(
        receive(&mut stream, server).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    assert!(stream.is_closed());
    assert_eq!(
        receive(&mut stream, input(3, "d")).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
}

#[test]
fn neither_a_part_nor_a_list_with_a_continuation_is_a_whole_snapshot() {
    let paged = store_api::Event {
        event: Some(store_api::event::Event::Snapshot(store_api::Listed {
            records: vec![tray("a").into()],
            next: Some(tray("a").key.to_string()),
        })),
        initial_conditions: None,
    };
    for incomplete in [part("a", false), part("b", true), paged.clone()] {
        assert!(Event::try_from(incomplete).is_err());
    }
    let mut stream = Stream::new(None);
    assert_eq!(
        receive(&mut stream, message(paged)).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(stream.is_closed());
}

#[test]
fn only_the_final_part_can_announce_the_condition_count() {
    let mut invalid = part("a", false);
    invalid.initial_conditions = Some(0);
    let mut stream = Stream::new(None);
    assert_eq!(
        receive(&mut stream, message(invalid)).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(stream.is_closed());

    let mut stream = Stream::new(None);
    let mut last = part("b", true);
    last.initial_conditions = Some(1);
    assert_eq!(receive(&mut stream, input(2, "a")).unwrap(), Step::Buffered);
    assert_eq!(
        receive(&mut stream, message(last)).unwrap(),
        Step::Ready(Event::Snapshot(vec![tray("a"), tray("b")]))
    );
    assert!(!stream.opening_complete());
    let report = Condition {
        namespace: "garden".into(),
        name: "watered".into(),
        status: false,
        reason: "dry".into(),
        since: String::new(),
        source: Vec::new(),
    };
    receive(&mut stream, message(Event::Condition(report).into())).unwrap();
    assert!(stream.opening_complete());
    assert!(receive(&mut stream, input(6, "c")).is_err());
    assert!(!stream.opening_complete());
}

/// Does the wire adapter preserve the difference between a missing
/// count and a known zero, even across a timeout or interruption?
#[test]
fn condition_cases() {
    let mut output = String::from("mask\topening\tfirst\tsecond\tthird\tfourth\n");
    for mask in 0..1024u32 {
        let mut stream = Stream::new(None);
        write!(output, "{mask}").unwrap();
        for index in 0..5 {
            let code = (mask >> (2 * index)) & 3;
            let reply = if index == 0 {
                let mut opening: store_api::Event = Event::Snapshot(vec![]).into();
                opening.initial_conditions = code.checked_sub(1);
                message(opening)
            } else {
                match code {
                    0 => message(
                        Event::Condition(Condition {
                            namespace: "garden".into(),
                            name: format!("bed-{index}"),
                            status: true,
                            reason: String::new(),
                            since: String::new(),
                            source: Vec::new(),
                        })
                        .into(),
                    ),
                    1 => message(Event::Updated(tray("a")).into()),
                    2 => Err(io::ErrorKind::TimedOut.into()),
                    _ => Ok(Ok(None)),
                }
            };
            let step = receive(&mut stream, reply);
            assert_eq!(step.is_err(), stream.is_closed());
            output.push('\t');
            match stream.pending_conditions() {
                Some(n) => write!(output, "{n}").unwrap(),
                None if stream.is_closed() => output.push('x'),
                None => output.push('?'),
            }
        }
        output.push('\n');
    }
    assert!(output.contains("\n3\t2\t1\t0\t0\t0\n"));
    if let Some(file) = std::env::var_os("CONDITIONS_OUT") {
        std::fs::write(file, output).unwrap();
    }
}
