// SPDX-License-Identifier: MPL-2.0

//! Navigate a system across a connection. The reader keeps one question
//! and one continuation. Each reply must belong to both. The serving
//! system projects the answer under current grants before taking a page.
//!
//! A host can publish a condition or a whole collection as evidence. Keep
//! those distinct from an individual record, even when the names coincide.

use crate::client::{Client, Collection, Invalid, ScopedAddress, Source};
use std::{cmp::Ordering, num::NonZeroU32};

/// A place at which a reader can begin or end a step.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Point {
    /// One record in its storage partition.
    Record(ScopedAddress),
    /// A judgment about a named condition.
    Condition {
        /// The subject that owns this judgment.
        namespace: String,
        /// Its name within that subject.
        name: String,
    },
    /// A reference to every instance, kept as a single link.
    Collection(Collection),
}

impl From<&ScopedAddress> for Point {
    fn from(key: &ScopedAddress) -> Self {
        Self::Record(key.clone())
    }
}

impl Point {
    /// Refuse partial or contradictory addresses from either peer.
    pub fn valid(&self) -> bool {
        match self {
            Self::Record(key) => key.name().is_some(),
            Self::Collection(c) => {
                c.matches_namespace() && crate::foundation::record::names::is_record_type(&c.r#type)
            }
            Self::Condition { namespace, name } => !namespace.is_empty() && !name.is_empty(),
        }
    }
}

/// The meaning supplied by the publisher. No role confers a grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// A field mentions another subject.
    Reference,
    /// The target belongs to the source.
    Member,
    /// The source identifies its evidence.
    Cause,
    /// A published change names a document it affected.
    Change,
}

impl Role {
    /// Stable vocabulary shared by person-facing and machine-facing clients.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reference => "reference",
            Self::Member => "member",
            Self::Cause => "cause",
            Self::Change => "change",
        }
    }
}

/// A disclosed relationship. Its direction stays fixed during a reverse lookup.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Edge {
    /// The record or judgment making the statement.
    pub source: Point,
    /// Path through the disclosed fields, including any list positions.
    pub field: String,
    /// What the statement means.
    pub role: Role,
    /// The subject the field names.
    pub target: Point,
    /// A particular field on the target when the statement names one.
    pub target_field: Option<String>,
}

/// Each question takes a single step, even around a cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Read outgoing relationships.
    Links,
    /// Look back from a destination.
    References,
    /// Follow only declarations of direct membership.
    Members,
    /// Look back only at published changes.
    History,
    /// Follow only the evidence a source cites.
    Why,
}

/// The anchor and direction cannot change between pages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// The caller's starting address.
    pub root: Point,
    /// The step to take.
    pub direction: Direction,
}

impl Question {
    /// A collection can be cited as a whole. Only a record can publish a
    /// membership list or be the setting affected by a published change.
    pub fn valid(&self) -> bool {
        self.root.valid()
            && match &self.root {
                Point::Record(_) => true,
                Point::Condition { .. } => matches!(
                    self.direction,
                    Direction::Links | Direction::Why | Direction::References
                ),
                Point::Collection(_) => self.direction == Direction::References,
            }
    }

    /// Shared by the host selecting rows and the client checking them.
    pub fn accepts(&self, edge: &Edge) -> bool {
        if !edge.source.valid()
            || !edge.target.valid()
            || edge.field.is_empty()
            || matches!(edge.source, Point::Collection(_))
            || edge
                .target_field
                .as_ref()
                .is_some_and(|s| s.is_empty() || !matches!(edge.target, Point::Record(_)))
            || (matches!(edge.role, Role::Member | Role::Change)
                && (!matches!(edge.source, Point::Record(_))
                    || !matches!(edge.target, Point::Record(_))
                    || edge.target_field.is_some()))
        {
            return false;
        }
        let from = self.root == edge.source;
        let to = self.root == edge.target;
        match self.direction {
            Direction::Links => from,
            Direction::References => {
                to || matches!((&self.root, &edge.target),
                (Point::Record(k),Point::Collection(c)) if k.is_in(c))
            }
            Direction::Members => from && edge.role == Role::Member,
            Direction::History => to && edge.role == Role::Change,
            Direction::Why => from && edge.role == Role::Cause,
        }
    }

    /// Numbered change records run newest first. Break ties by the
    /// complete relationship so equal numbers never merge distinct writers.
    pub fn compare(&self, left: &Edge, right: &Edge) -> Ordering {
        let number = |e: &Edge| match &e.source {
            Point::Record(k) => k.id.parse::<u64>().ok(),
            _ => None,
        };
        if self.direction == Direction::History {
            number(right)
                .cmp(&number(left))
                .then_with(|| left.cmp(right))
        } else {
            left.cmp(right)
        }
    }
}

/// A position within one ordered, disclosed answer. The fingerprint
/// detects a changed answer. It cannot authorize a read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    /// Number of disclosed rows already read.
    pub offset: u64,
    /// Identity of the disclosed relationships for this question.
    pub snapshot: [u8; 32],
}

/// One bounded reply from a host.
pub struct Steps {
    /// Echoed question, checked before exposing rows.
    pub question: Question,
    /// Start of this page, even on the first response.
    pub start: Position,
    /// Visible, strictly ordered relationships.
    pub rows: Vec<Edge>,
    /// Another disclosed row exists.
    pub more: bool,
}

/// Additional reads a host supports when it can resolve relationships.
pub trait Routes: Source {
    /// The schema is a record with its own read permissions.
    fn schema(&self, collection: &Collection) -> ScopedAddress;
    /// Recheck access and refuse a stale continuation.
    fn navigate(
        &mut self,
        question: &Question,
        position: Option<Position>,
        limit: NonZeroU32,
    ) -> Result<Steps, Self::Error>;
}

/// An exclusive borrow of a reader. Drop this walk to change questions.
pub struct Walk<'a, S> {
    source: &'a mut S,
    question: Question,
    position: Option<Position>,
    last: Option<Edge>,
    done: bool,
}

impl<S: Routes> Client<S> {
    /// Read a collection's own schema through the usual checked lookup.
    pub fn describe(&mut self, collection: &Collection) -> Result<Option<S::Item>, S::Error> {
        if collection.namespace().is_empty() || !collection.matches_namespace() {
            return Err(Invalid::Scope.into());
        }
        self.get(&self.source.schema(collection))
    }

    fn walk(&mut self, root: impl Into<Point>, direction: Direction) -> Walk<'_, S> {
        self.resume(
            Question {
                root: root.into(),
                direction,
            },
            None,
        )
    }

    /// A different process can ask for the next page. Only the host can
    /// establish whether the supplied position still belongs to the visible
    /// answer. The client checks the echoed question and position on return.
    pub fn resume(&mut self, question: Question, position: Option<Position>) -> Walk<'_, S> {
        Walk {
            source: &mut self.source,
            question,
            position,
            last: None,
            done: false,
        }
    }

    /// Outgoing links of a record or condition.
    pub fn links(&mut self, root: impl Into<Point>) -> Walk<'_, S> {
        self.walk(root, Direction::Links)
    }
    /// Relationships pointing here, including citations of a whole collection.
    pub fn references(&mut self, root: impl Into<Point>) -> Walk<'_, S> {
        self.walk(root, Direction::References)
    }
    /// Direct members, excluding all ordinary mentions.
    pub fn members(&mut self, root: &ScopedAddress) -> Walk<'_, S> {
        self.walk(root, Direction::Members)
    }
    /// Published changes to this address. The host's private journal stays private.
    pub fn history(&mut self, root: &ScopedAddress) -> Walk<'_, S> {
        self.walk(root, Direction::History)
    }
    /// Explicit citations behind a record or judgment.
    pub fn why(&mut self, root: impl Into<Point>) -> Walk<'_, S> {
        self.walk(root, Direction::Why)
    }
}

impl<S: Routes> Walk<'_, S> {
    /// Fetch up to the requested number. An interruption, a stale page
    /// or a malformed answer is an error, never the end of the list.
    pub fn page(&mut self, limit: NonZeroU32) -> Result<Vec<Edge>, S::Error> {
        if self.done {
            return Ok(vec![]);
        }
        if !self.question.valid() {
            return Err(Invalid::Scope.into());
        }
        if self.position.is_some_and(|p| p.offset == 0) {
            return Err(Invalid::Cursor.into());
        }
        let page = self.source.navigate(&self.question, self.position, limit)?;
        if page.question != self.question || page.rows.iter().any(|row| !self.question.accepts(row))
        {
            return Err(Invalid::Scope.into());
        }
        if self
            .position
            .map_or(page.start.offset != 0, |p| p != page.start)
            || (page.more || self.position.is_some()) && page.rows.is_empty()
        {
            return Err(Invalid::Cursor.into());
        }
        if page.rows.len() > limit.get() as usize {
            return Err(Invalid::Limit.into());
        }
        let mut previous = self.last.as_ref();
        for row in &page.rows {
            if previous.is_some_and(|prev| self.question.compare(prev, row) != Ordering::Less) {
                return Err(Invalid::Order.into());
            }
            previous = Some(row);
        }
        self.position = Some(Position {
            offset: page
                .start
                .offset
                .checked_add(page.rows.len() as u64)
                .ok_or(Invalid::Cursor)?,
            ..page.start
        });
        self.last = page.rows.last().cloned();
        self.done = !page.more;
        Ok(page.rows)
    }

    /// A terminal page has no successor, even if it is exactly full.
    pub fn continuation(&self) -> Option<Position> {
        if self.done { None } else { self.position }
    }

    /// True only after a response says it contains the last visible row.
    pub fn finished(&self) -> bool {
        self.done
    }
}
