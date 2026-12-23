// SPDX-License-Identifier: MPL-2.0

//! These examples model what an adapter is allowed to deliver. A record
//! is just an address and an empty payload here. Even an empty payload
//! can carry information through the existence and order of events.
use ouro::client::{
    ScopedAddress,
    watch::{Event, Fault, Frame, Step, Stream},
};
use ouro::foundation::record::Stored;
type Row = Stored<(), ()>;
type Watch = Stream<Row, &'static str>;

fn tray(id: &str) -> Row {
    Row {
        key: ScopedAddress::of("garden.beds.Tray.v1.state", id),
        version: 1,
        spec: (),
        phase: (),
        finalizers: vec![],
    }
}

#[test]
fn a_whole_opening_can_be_empty_without_being_incomplete() {
    for count in [None, Some(0), Some(1)] {
        let mut watch = Watch::new(None);
        let opening = Event::Snapshot(vec![]);
        assert_eq!(
            watch.receive_with_count(Frame::Message(opening.clone()), count),
            Ok(Step::Ready(opening))
        );
        assert_eq!(watch.pending_conditions(), count);
        assert_eq!(watch.opening_complete(), count == Some(0));
        watch
            .receive(Frame::Message(Event::Condition("ready")))
            .unwrap();
        assert_eq!(watch.pending_conditions(), count.map(|_| 0));
        assert_eq!(watch.opening_complete(), count.is_some());
        watch.receive(Frame::End).unwrap_err();
        assert!(!watch.opening_complete());
    }
}

#[test]
fn a_disconnected_or_malformed_prefix_cannot_outlive_its_stream() {
    let mut other = tray("c");
    other.key = ouro::client::ScopedAddress::new("garden", &other.key.r#type, &other.key.id);
    for (fault, expected) in [
        (Frame::Message(Event::Created(tray("c"))), Fault::Sequence),
        (Frame::Message(Event::Snapshot(vec![])), Fault::Sequence),
        (
            Frame::Part {
                rows: vec![tray("a")],
                last: true,
            },
            Fault::Duplicate,
        ),
        (
            Frame::Part {
                rows: vec![other],
                last: true,
            },
            Fault::Scope,
        ),
        (Frame::End, Fault::Closed),
    ] {
        let mut watch = Watch::new(None);
        assert_eq!(
            watch.receive(Frame::Part {
                rows: vec![tray("a")],
                last: false
            }),
            Ok(Step::Buffered)
        );
        assert_eq!(watch.receive(fault), Err(expected));
        assert_eq!(watch.receive(Frame::Timeout), Err(Fault::Closed));
        assert_eq!(
            watch.receive(Frame::Part {
                rows: vec![tray("b")],
                last: true
            }),
            Err(Fault::Closed)
        );
        assert!(!watch.opening_complete());
    }
}

#[test]
fn a_collection_watch_never_carries_conditions_or_another_collection() {
    let mut other = tray("a");
    other.key = ouro::client::ScopedAddress::new(
        other.key.namespace(),
        "garden.beds.Pot.v1.state",
        &other.key.id,
    );
    for event in [
        Event::Created(other.clone()),
        Event::Updated(other.clone()),
        Event::Deleted(other),
        Event::Condition("ready"),
        Event::Cleared("ready"),
    ] {
        let mut watch = Watch::new(Some(tray("a").key.collection()));
        watch
            .receive(Frame::Message(Event::Snapshot(vec![])))
            .unwrap();
        assert!(watch.opening_complete());
        assert_eq!(watch.receive(Frame::Message(event)), Err(Fault::Scope));
        assert!(!watch.opening_complete());
    }
}

#[test]
fn ordered_delivery_keeps_identical_revisions_and_receipts_without_bodies() {
    let mut watch = Watch::new(Some(tray("a").key.collection()));
    // A deletion can be the only permitted receipt for a private row.
    // Two projected updates can also share a revision when grants change.
    for event in [
        Event::Snapshot(vec![]),
        Event::Deleted(tray("a")),
        Event::Created(tray("b")),
        Event::Updated(tray("b")),
        Event::Updated(tray("b")),
        Event::Deleted(tray("b")),
    ] {
        assert_eq!(
            watch.receive(Frame::Message(event.clone())),
            Ok(Step::Ready(event))
        );
    }
}

#[test]
fn only_the_declared_reports_can_finish_an_opening() {
    for event in [
        Event::Cleared("light"),
        Event::Created(tray("a")),
        Event::Snapshot(vec![]),
    ] {
        let mut watch = Watch::new(None);
        watch
            .receive_with_count(Frame::Message(Event::Snapshot(vec![])), Some(2))
            .unwrap();
        watch
            .receive(Frame::Message(Event::Condition("water")))
            .unwrap();
        assert_eq!(watch.receive(Frame::Timeout), Ok(Step::TimedOut));
        assert!(!watch.opening_complete());
        assert_eq!(watch.receive(Frame::Message(event)), Err(Fault::Sequence));
        assert!(watch.is_closed());
    }
}
