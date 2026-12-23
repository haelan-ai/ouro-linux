// SPDX-License-Identifier: MPL-2.0

//! Every four-message history in the Lean experiment. The position of
//! each message names its tray so losing a buffered row changes the output.
use ouro::client::{
    Collection, ScopedAddress,
    watch::{Event, Frame, Step, Stream},
};
use ouro::foundation::record::Stored;

type Row = Stored<(), ()>;

fn tray(id: &str) -> Row {
    Row {
        key: ScopedAddress::of("garden.Tray.v1.state", id),
        version: 1,
        spec: (),
        phase: (),
        finalizers: vec![],
    }
}

fn input(code: u32, id: &str) -> Frame<Row, ()> {
    let mut row = tray(id);
    match code {
        0 => Frame::Message(Event::Snapshot(vec![])),
        1 => Frame::Message(Event::Snapshot(vec![row])),
        2 | 3 => Frame::Part {
            rows: vec![row],
            last: code == 3,
        },
        4 => Frame::Message(Event::Updated(row)),
        5 => Frame::Timeout,
        6 => Frame::End,
        _ => {
            row.key = ouro::client::ScopedAddress::new(
                row.key.namespace(),
                "garden.Pot.v1.state",
                &row.key.id,
            );
            Frame::Message(Event::Snapshot(vec![row]))
        }
    }
}

pub fn compare() {
    println!("mask\tfirst\tsecond\tthird\tfourth");
    for mask in 0..4096u32 {
        let mut stream = Stream::new(Some(Collection::of("garden.Tray.v1.state")));
        let mut line = mask.to_string();
        for (index, id) in ["a", "b", "c", "d"].into_iter().enumerate() {
            line.push('\t');
            match stream.receive(input((mask >> (3 * index)) & 7, id)) {
                Ok(Step::Buffered) => line.push('-'),
                Ok(Step::TimedOut) => line.push('t'),
                Ok(Step::Ready(Event::Snapshot(rows))) => {
                    line.push('s');
                    for row in rows {
                        line.push_str(&row.key.id);
                    }
                }
                Ok(Step::Ready(Event::Updated(row))) => {
                    line.push('u');
                    line.push_str(&row.key.id);
                }
                Ok(_) => panic!("unexpected event"),
                Err(_) => line.push('x'),
            }
        }
        println!("{line}");
    }
}

/// Check each prefix, including the point when the last report arrives.
/// A question mark means that the opening supplied no count.
pub fn conditions() {
    println!("mask\topening\tfirst\tsecond\tthird\tfourth");
    for mask in 0..1024u32 {
        let mut stream = Stream::new(None);
        let mut line = mask.to_string();
        for index in 0..5 {
            let code = (mask >> (2 * index)) & 3;
            let step = if index == 0 {
                stream.receive_with_count(
                    Frame::Message(Event::Snapshot(Vec::new())),
                    code.checked_sub(1),
                )
            } else {
                stream.receive(match code {
                    0 => Frame::Message(Event::Condition(index)),
                    1 => Frame::Message(Event::Updated(tray("a"))),
                    2 => Frame::Timeout,
                    _ => Frame::End,
                })
            };
            assert_eq!(step.is_err(), stream.is_closed());
            line.push('\t');
            match stream.pending_conditions() {
                Some(n) => line.push_str(&n.to_string()),
                None if stream.is_closed() => line.push('x'),
                None => line.push('?'),
            }
        }
        println!("{line}");
    }
}
