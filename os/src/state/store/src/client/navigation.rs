// SPDX-License-Identifier: MPL-2.0

//! A terminal invocation, a button press and a model tool call can each
//! ask for one page. Keep the address grammar and continuation identical
//! across all three. The node still decides what this connection may see.

use super::Client;
pub use crate::links::target;
use crate::{Collection, Key, Record, configuration, links};
pub use protocol::client::navigation::hosted::*;
use protocol::history::Hash;
use std::num::NonZeroU32;

mod snapshot;
pub use snapshot::{Reading, snapshot};

pub(super) fn schema_key(c: &Collection) -> Key {
    let name = if c.r#type.is_empty() {
        c.namespace()
    } else {
        &c.r#type
    };
    Key::new(c.namespace(), &format!("{name}.schema"), "default")
}

/// A bare type identifies the unnamed record. Append /* for all instances.
pub fn parse(text: &str) -> Result<Point, String> {
    let invalid = || "expected a record, collection, condition or document address".to_owned();
    let point = if let Some(id) = text.strip_prefix("document:") {
        Point::Record(configuration::document_key(id).ok_or_else(invalid)?)
    } else {
        let (point, field) = links::any(text).and_then(target).ok_or_else(invalid)?;
        if field.is_some() {
            return Err("use the address of the record without a field selector".into());
        }
        point
    };
    point.valid().then_some(point).ok_or_else(invalid)
}

/// Preserve the partition and the distinction between a collection and an instance.
pub fn address(point: &Point) -> String {
    match point {
        Point::Record(key) => key.to_string(),
        Point::Collection(c) => c.every(),
        Point::Condition { namespace, name } => format!("{namespace}/{name}"),
    }
}

/// Check which direct read applies before opening a connection.
pub fn validate_read(root: &Point, describe: bool) -> Result<(), String> {
    match root {
        _ if !root.valid() => Err("invalid address".into()),
        Point::Record(_) => Ok(()),
        Point::Collection(_) if describe => Ok(()),
        _ if describe => Err("describe needs a record or collection".into()),
        _ => Err("get needs one record".into()),
    }
}

/// An absent answer never distinguishes a missing record from a hidden one.
pub fn read(client: &mut Client, root: &Point, describe: bool) -> Result<Option<Record>, String> {
    read_from(&mut client.reader(), root, describe)
}

/// Read the same address on a connection or an already disclosed snapshot.
pub fn read_from<S: Routes<Error = super::Error>>(
    reader: &mut protocol::client::Client<S>,
    root: &Point,
    describe: bool,
) -> Result<Option<S::Item>, String> {
    validate_read(root, describe)?;
    match root {
        Point::Record(key) if describe => reader.describe(&key.collection()),
        Point::Record(key) => reader.get(key),
        Point::Collection(c) => reader.describe(c),
        Point::Condition { .. } => return Err("use why for a condition".into()),
    }
    .map_err(|e| e.to_string())
}

/// One step. Keep the original direction even for references and history.
#[derive(Debug)]
pub struct Batch {
    pub rows: Vec<Edge>,
    pub next: Option<String>,
}

/// Encode a position as text so another invocation can ask for the next page.
/// This token grants no access and contains no record bodies.
pub fn encode_position(position: Position) -> String {
    format!("{}.{}", position.offset, Hash(position.snapshot))
}

/// Reject zero, overflow, incomplete snapshots and alternate spellings.
pub fn decode_position(text: &str) -> Option<Position> {
    let (offset, snapshot) = text.split_once('.')?;
    let position = Position {
        offset: offset.parse().ok()?,
        snapshot: Hash::parse(snapshot)?.0,
    };
    (position.offset > 0 && encode_position(position) == text).then_some(position)
}

fn request(
    root: &Point,
    direction: Direction,
    after: Option<&str>,
    limit: u32,
) -> Result<(Question, Option<Position>, NonZeroU32), String> {
    let question = Question {
        root: root.clone(),
        direction,
    };
    if !question.valid() {
        return Err("this direction does not apply to that address".into());
    }
    let limit = NonZeroU32::new(limit)
        .filter(|n| n.get() <= 128)
        .ok_or("limit must be between 1 and 128")?;
    let position = after
        .map(|text| decode_position(text).ok_or("invalid navigation continuation"))
        .transpose()?;
    Ok((question, position, limit))
}

/// Check the spelling locally. Checking freshness requires the reader's answer.
pub fn validate(
    root: &Point,
    direction: Direction,
    after: Option<&str>,
    limit: u32,
) -> Result<(), String> {
    request(root, direction, after, limit).map(|_| ())
}

/// Fetch just the requested page. A changed answer must be restarted explicitly.
pub fn follow(
    client: &mut Client,
    direction: Direction,
    root: &Point,
    after: Option<&str>,
    limit: u32,
) -> Result<Batch, String> {
    follow_from(&mut client.reader(), direction, root, after, limit)
}

/// Both sources use the same question, continuation and page checks.
pub fn follow_from<S: Routes<Error = super::Error>>(
    reader: &mut protocol::client::Client<S>,
    direction: Direction,
    root: &Point,
    after: Option<&str>,
    limit: u32,
) -> Result<Batch, String> {
    let (question, position, limit) = request(root, direction, after, limit)?;
    let mut walk = reader.resume(question, position);
    let rows = walk.page(limit).map_err(|e| e.to_string())?;
    Ok(Batch {
        rows,
        next: walk.continuation().map(encode_position),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_and_record_names_agree_without_guessing_a_collection() {
        let ty = "garden.east.Valve.v1.configuration";
        let unnamed = parse(&format!("document:{ty}")).unwrap();
        let named = parse(&format!("document:{ty}/east")).unwrap();
        let collection = parse(&format!("{ty}/*")).unwrap();
        assert_eq!(
            named,
            parse("garden.east.Valve.v1.configuration/east").unwrap()
        );
        assert_ne!(unnamed, named);
        assert_ne!(unnamed, collection);
        assert_eq!(unnamed, parse(ty).unwrap());
        assert!(parse(&format!("{ty}/default")).is_err());
        assert_eq!(collection, parse(&format!("{ty}/*")).unwrap());
        for point in [
            unnamed,
            named,
            collection,
            parse("garden.east/open").unwrap(),
            parse("garden.east.Valve.v1.state/a/b").unwrap(),
        ] {
            assert_eq!(parse(&address(&point)), Ok(point));
        }
        for text in [
            "garden/garden.east.Valve.v1.state/x",
            "garden/east.Valve.v1.state/x",
            "document:garden.Valve.v1.state",
            "document:garden.Valve.v1.configuration/",
            "document:garden.Valve.v1.configuration/*",
            "document:garden.Valve.v1.configuration/a/b",
            "garden.Valve.v1.state/west#reading",
            "garden.Valve.v1.state/",
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_continuation_has_one_spelling_and_never_selects_another_operation() {
        let token = encode_position(Position {
            offset: 1,
            snapshot: [0xab; 32],
        });
        let condition = parse("garden/open").unwrap();
        let collection = parse("garden.Valve.v1.state/*").unwrap();
        for bad in [
            "".into(),
            format!("0{token}"),
            token.to_uppercase(),
            format!("{token}0"),
            "1.ø".into(),
        ] {
            assert!(validate(&condition, Direction::Why, Some(&bad), 1).is_err());
        }
        assert!(validate(&condition, Direction::Why, Some(&token), 1).is_ok());
        assert!(validate(&condition, Direction::History, None, 1).is_err());
        assert!(validate(&collection, Direction::Links, None, 1).is_err());
        assert!(validate(&collection, Direction::References, None, 128).is_ok());
        for limit in [0, 129, u32::MAX] {
            assert!(validate(&condition, Direction::Why, None, limit).is_err());
        }
        assert!(validate_read(&collection, true).is_ok());
        assert!(validate_read(&collection, false).is_err());
        assert!(validate_read(&condition, true).is_err());
    }
}
