// SPDX-License-Identifier: MPL-2.0

//! One step over readings already disclosed to one reader. The live
//! service applies its grants and masks before supplying each reading.
//! A saved view can only supply what survived its projection.

use crate::{
    Key,
    api::store as wire,
    links::{self, Address},
};
use prost::Message;
use protocol::client::navigation::hosted::{Direction, Edge, Point, Position, Question, Role};
use tonic::Status;

pub(crate) type Fields = Vec<(Vec<links::Step>, links::Mark, Role)>;

// Bind roles to field paths. Only a state's top-level source has an
// implicit role. An intent owns even a field named source.
pub(crate) fn fields(shape: &yaml::Value, observation: bool, direction: Direction) -> Fields {
    let roles = links::marked(shape, links::RELATION);
    links::marks(shape)
        .into_iter()
        .filter_map(|(path, mark)| {
            let role = match roles
                .iter()
                .find(|(way, _)| *way == path)
                .map(|(_, v)| v.as_str())
            {
                Some("member") => Role::Member,
                Some("cause") => Role::Cause,
                Some("change") => Role::Change,
                None if observation
                    && matches!(path.as_slice(), [links::Step::Field(name)] if name == crate::described::SOURCE_NAME) =>
                {
                    Role::Cause
                }
                _ => Role::Reference,
            };
            let relevant = match direction {
                Direction::History => role == Role::Change,
                Direction::Members => role == Role::Member,
                Direction::Why => role == Role::Cause,
                Direction::Links | Direction::References => true,
            };
            relevant.then_some((path, mark, role))
        })
        .collect()
}

pub(crate) struct Answer<'a> {
    question: &'a Question,
    rows: Vec<Edge>,
}

impl<'a> Answer<'a> {
    pub(crate) fn new(question: &'a Question) -> Self {
        Self {
            question,
            rows: Vec::new(),
        }
    }

    fn add(&mut self, source: &Point, field: String, role: Role, address: Address) {
        let Some((target, target_field)) = links::target(address) else {
            return;
        };
        let edge = Edge {
            source: source.clone(),
            field,
            role,
            target,
            target_field,
        };
        if self.question.accepts(&edge) {
            self.rows.push(edge);
        }
    }

    pub(crate) fn record(&mut self, key: &Key, spec: &[u8], paths: &Fields) {
        let source = Point::from(key);
        let values = crate::Read::of(spec).values;
        for (path, mark, role) in paths {
            for (field, value) in links::at(&values, path) {
                if value != crate::sensitive::MASK
                    && let Some(target) = links::address(mark, &value)
                {
                    self.add(&source, field, *role, target);
                }
            }
        }
    }

    pub(crate) fn condition(&mut self, source: &Point, citations: &[String]) {
        for item in citations {
            if let Some(target) = links::any(item) {
                self.add(source, "source".into(), Role::Cause, target);
            }
        }
    }

    // A published change can outlive the setting it names. The caller
    // checks the root collection even when the setting no longer exists.
    pub(crate) fn visible(mut self, present: impl Fn(&Point) -> bool) -> Vec<Edge> {
        if self.question.direction != Direction::History {
            self.rows.retain(|edge| present(&edge.target));
        }
        self.rows
    }
}

// Recompute the authorized answer for every page. A continuation becomes
// stale only when this answer changes. A global revision would reveal
// unrelated writes, including ones this reader cannot see.
pub(crate) fn page(
    question: &Question,
    mut rows: Vec<Edge>,
    after: Option<Position>,
    limit: u32,
) -> Result<wire::NavigationPage, Status> {
    rows.sort_unstable_by(|a, b| question.compare(a, b));
    rows.dedup();
    let query = wire::Question::from(question);
    let mut identity = query.encode_length_delimited_to_vec();
    let rows: Vec<_> = rows.into_iter().map(wire::Edge::from).collect();
    for row in &rows {
        row.encode_length_delimited(&mut identity)
            .expect("a vector grows");
    }
    let snapshot = protocol::sha256(&identity);
    if after.is_some_and(|p| p.snapshot != snapshot || p.offset >= rows.len() as u64) {
        return Err(Status::aborted(
            "the visible answer changed or the position is invalid, start again",
        ));
    }
    let start = after.unwrap_or(Position {
        offset: 0,
        snapshot,
    });
    let mut reply = wire::NavigationPage {
        question: Some(query),
        start: Some(start.into()),
        rows: vec![],
        more: false,
    };
    // Leave room for message framing. Never truncate one relationship.
    let mut bytes = reply.encoded_len() + 16;
    if bytes > crate::PAGE {
        return Err(Status::resource_exhausted("navigation address too large"));
    }
    for row in rows.into_iter().skip(start.offset as usize) {
        bytes += row.encoded_len() + 11;
        if bytes > crate::PAGE || reply.rows.len() >= limit.min(128) as usize {
            if reply.rows.is_empty() {
                return Err(Status::resource_exhausted("navigation row too large"));
            }
            reply.more = true;
            break;
        }
        reply.rows.push(row);
    }
    Ok(reply)
}
