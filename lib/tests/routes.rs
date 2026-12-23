// SPDX-License-Identifier: MPL-2.0

//! Treat the peer as fallible. An interrupted lookup must not silently
//! turn into a partial or mixed answer.
use ouro::Client;
use ouro::client::navigation::hosted::*;
use ouro::client::{Collection, Invalid, Page, ScopedAddress, Source, Summary};
use ouro::foundation::record::Stored;
use std::{collections::VecDeque, num::NonZeroU32};

struct Peer(VecDeque<Steps>);

impl Source for Peer {
    type Item = Stored<Vec<u8>, ()>;
    type Error = Invalid;
    fn lookup(&mut self, _: &ScopedAddress) -> Result<Option<Self::Item>, Invalid> {
        panic!("no extra lookup")
    }
    fn scan(
        &mut self,
        _: &Collection,
        _: Option<&str>,
        _: u32,
    ) -> Result<Page<Self::Item>, Invalid> {
        panic!("no scan")
    }
    fn discover(&mut self, _: Option<&str>) -> Result<Vec<Summary>, Invalid> {
        panic!("no discovery")
    }
}

impl Routes for Peer {
    fn schema(&self, _: &Collection) -> ScopedAddress {
        panic!("no schema")
    }
    fn navigate(
        &mut self,
        _: &Question,
        _: Option<Position>,
        _: NonZeroU32,
    ) -> Result<Steps, Invalid> {
        self.0.pop_front().ok_or(Invalid::Cursor)
    }
}

#[test]
fn the_namespace_and_type_have_to_agree_before_a_schema_lookup() {
    let mut reader = Client::new(Peer(VecDeque::new()));
    let wrong = Collection::new("garden", "weather.Room.v1.state");
    assert!(matches!(reader.describe(&wrong), Err(Invalid::Scope)));
}

fn room(id: &str) -> ScopedAddress {
    ScopedAddress::of("garden.Room.v1.state", id)
}
fn page(id: &str, offset: u64) -> Steps {
    let root = Point::from(&room("house"));
    Steps {
        question: Question {
            root: root.clone(),
            direction: Direction::Members,
        },
        start: Position {
            offset,
            snapshot: [7; 32],
        },
        rows: vec![Edge {
            source: root,
            field: "rooms".into(),
            role: Role::Member,
            target: Point::from(&room(id)),
            target_field: None,
        }],
        more: offset == 0,
    }
}

#[test]
fn the_next_response_has_to_continue_the_same_question_and_snapshot() {
    let check = |second: Steps| {
        let mut reader = Client::new(Peer([page("a", 0), second].into()));
        let mut rows = reader.members(&room("house"));
        assert_eq!(rows.page(NonZeroU32::MIN).unwrap(), page("a", 0).rows);
        rows.page(NonZeroU32::MIN)
    };
    let mut changed = page("b", 1);
    changed.start.snapshot = [8; 32];
    assert_eq!(check(changed), Err(Invalid::Cursor));
    assert_eq!(check(page("b", 2)), Err(Invalid::Cursor));
    assert_eq!(check(page("a", 1)), Err(Invalid::Order));
    let mut swapped = page("b", 1);
    swapped.question.direction = Direction::Links;
    assert_eq!(check(swapped), Err(Invalid::Scope));
    let mut ordinary = page("b", 1);
    ordinary.rows[0].role = Role::Reference;
    assert_eq!(check(ordinary), Err(Invalid::Scope));
    let mut unrelated = page("b", 1);
    unrelated.rows[0].source = Point::from(&room("elsewhere"));
    assert_eq!(check(unrelated), Err(Invalid::Scope));
    let mut extra = page("b", 1);
    extra.rows.extend(page("c", 1).rows);
    assert_eq!(check(extra), Err(Invalid::Limit));
    let mut empty = page("b", 1);
    empty.rows.clear();
    assert_eq!(check(empty), Err(Invalid::Cursor));
    assert_eq!(check(page("b", 1)).unwrap(), page("b", 1).rows);
}

#[test]
fn a_collection_citation_remains_one_reference_and_never_confers_membership() {
    let key = room("a");
    let mut edge = page("a", 0).rows.pop().unwrap();
    edge.role = Role::Reference;
    edge.target = Point::Collection(key.collection());
    let question = Question {
        root: Point::from(&key),
        direction: Direction::References,
    };
    assert!(question.accepts(&edge));
    assert!(
        !Question {
            root: edge.source.clone(),
            direction: Direction::Members
        }
        .accepts(&edge)
    );
    edge.role = Role::Member;
    assert!(!question.accepts(&edge));
    edge.role = Role::Reference;
    edge.target = Point::Collection(Collection::new("garden", "garden.beds.Room.v1.state"));
    assert!(!question.accepts(&edge));
}

#[test]
fn a_new_reader_can_continue_only_at_the_returned_position() {
    let first = page("a", 0);
    let question = first.question.clone();
    let mut reader = Client::new(Peer([first].into()));
    let mut walk = reader.resume(question.clone(), None);
    assert_eq!(walk.continuation(), None);
    walk.page(NonZeroU32::MIN).unwrap();
    let token = walk.continuation().unwrap();
    assert_eq!(token.offset, 1);

    let mut other = Client::new(Peer([page("b", 1)].into()));
    let mut resumed = other.resume(question.clone(), Some(token));
    assert_eq!(resumed.page(NonZeroU32::MIN).unwrap(), page("b", 1).rows);
    assert!(resumed.finished());
    assert_eq!(resumed.continuation(), None);

    let mut wrong = Client::new(Peer([page("c", 2)].into()));
    assert!(matches!(
        wrong
            .resume(question.clone(), Some(token))
            .page(NonZeroU32::MIN),
        Err(Invalid::Cursor)
    ));
    let mut empty = Client::new(Peer([].into()));
    let zero = Position { offset: 0, ..token };
    assert!(matches!(
        empty.resume(question, Some(zero)).page(NonZeroU32::MIN),
        Err(Invalid::Cursor)
    ));
}
