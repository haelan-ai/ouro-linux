// SPDX-License-Identifier: MPL-2.0

//! Keep absence, a malformed message and an empty answer distinct.
//! In particular, a missing direction must never select a default query.
use super::store as wire;
use protocol::client::navigation::hosted::{
    Direction, Edge, Point, Position, Question, Role, Steps,
};
use wire::{edge::Role as R, point::Subject, question::Direction as D};

impl From<&Point> for wire::Point {
    fn from(point: &Point) -> Self {
        let subject = match point {
            Point::Record(k) => Subject::Record(k.clone().into()),
            Point::Condition { namespace, name } => Subject::Condition(wire::point::Judgment {
                namespace: namespace.clone(),
                name: name.clone(),
            }),
            Point::Collection(c) => Subject::Collection(c.clone().into()),
        };
        Self {
            subject: Some(subject),
        }
    }
}

impl wire::Point {
    fn decode_point(self) -> Option<Point> {
        let point = match self.subject? {
            Subject::Record(k) => Point::Record(k.into()),
            Subject::Collection(c) => Point::Collection(c.into()),
            Subject::Condition(j) => Point::Condition {
                namespace: j.namespace,
                name: j.name,
            },
        };
        point.valid().then_some(point)
    }
}

impl From<&Question> for wire::Question {
    fn from(q: &Question) -> Self {
        let direction = match q.direction {
            Direction::Links => D::Links,
            Direction::References => D::References,
            Direction::Members => D::Members,
            Direction::Why => D::Why,
            Direction::History => D::History,
        };
        Self {
            root: Some((&q.root).into()),
            direction: direction.into(),
        }
    }
}

impl wire::Question {
    pub(crate) fn checked(self) -> Option<Question> {
        let direction = match D::try_from(self.direction).ok()? {
            D::Unknown => return None,
            D::Links => Direction::Links,
            D::References => Direction::References,
            D::Members => Direction::Members,
            D::Why => Direction::Why,
            D::History => Direction::History,
        };
        let question = Question {
            root: self.root?.decode_point()?,
            direction,
        };
        question.valid().then_some(question)
    }
}

impl From<Position> for wire::Position {
    fn from(p: Position) -> Self {
        Self {
            offset: p.offset,
            snapshot: p.snapshot.to_vec(),
        }
    }
}

impl wire::Position {
    pub(crate) fn checked(self) -> Option<Position> {
        Some(Position {
            offset: self.offset,
            snapshot: self.snapshot.try_into().ok()?,
        })
    }
}

impl From<Edge> for wire::Edge {
    fn from(e: Edge) -> Self {
        let role = match e.role {
            Role::Reference => R::Reference,
            Role::Cause => R::Cause,
            Role::Member => R::Member,
            Role::Change => R::Change,
        };
        Self {
            source: Some((&e.source).into()),
            field: e.field,
            role: role.into(),
            target: Some((&e.target).into()),
            target_field: e.target_field,
        }
    }
}

impl wire::Edge {
    fn checked(self) -> Option<Edge> {
        let role = match R::try_from(self.role).ok()? {
            R::Unknown => return None,
            R::Reference => Role::Reference,
            R::Cause => Role::Cause,
            R::Member => Role::Member,
            R::Change => Role::Change,
        };
        Some(Edge {
            source: self.source?.decode_point()?,
            field: self.field,
            role,
            target: self.target?.decode_point()?,
            target_field: self.target_field,
        })
    }
}

impl wire::NavigationPage {
    pub(crate) fn checked(self) -> Option<Steps> {
        Some(Steps {
            question: self.question?.checked()?,
            start: self.start?.checked()?,
            rows: self
                .rows
                .into_iter()
                .map(wire::Edge::checked)
                .collect::<Option<_>>()?,
            more: self.more,
        })
    }
}
