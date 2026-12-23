// SPDX-License-Identifier: MPL-2.0

//! The lookup plugin's own side: what it offers, said once, and the parts
//! that need no node, so its tests run on any computer.
//!
//! It offers one intent with a lifetime, `lookup.Name.v1`: look a name up
//! with the name servers the node has, and say what came back. Nothing on
//! the node changes.
//!
//! ```yaml
//! api:
//!   namespace: lookup
//!   kind: Name
//!   version: v1
//! spec:
//!   name: example.com
//! ```
//!
//! The answer is in `lookup.Name.v1.state/<the intent's ID>`:
//!
//! ```text
//! phase=done
//! address=93.184.215.14
//! requester=admin
//! source=lookup/lookup.Name.v1/1797170000.12
//! ```

use std::{net::IpAddr, time::Duration};

use config::schema::{Described, Field, Nature, Observed, Shape};

#[cfg(test)]
mod tests;

pub const NAMESPACE: &str = "lookup";
/// The intent: what a person applies, and what an agent's document names
/// to have it as a tool.
pub const NAME: &str = "lookup.Name.v1";
/// Where each answer goes: the intent's type, as state.
pub const NAME_STATE: &str = "lookup.Name.v1.state";

/// How long the store keeps a lookup and its answer.
pub const LIFETIME: Duration = Duration::from_secs(5 * 60);
/// The most one lookup may take. It is under the 5 s the intake gives an
/// owner to take an intent, so the next one asked is still taken in time.
pub const PATIENCE: Duration = Duration::from_secs(4);

/// The intent's fields. The store publishes them with its class, so
/// `ouro` can check a document before sending it, and an agent's tool
/// takes exactly these parameters.
pub static SHAPE: Shape = Shape::Map(&[Field {
    name: "name",
    shape: Shape::Text,
    required: true,
    description: "the name to look up, such as example.com",
}]);
/// What asking for one does, in a line: all a model knows of the tool.
pub const DESCRIPTION: &str = "looks a name up with the node's own name servers, changing nothing; the addresses are in lookup.Name.v1.state";

/// What the store publishes for the intent, after its class.
pub fn schema() -> String {
    config::schema::published(&SHAPE, DESCRIPTION)
}

/// The value of the field `name` in an intent's spec, as the store holds
/// it: `name: value`, a line each.
pub fn field(spec: &str, name: &str) -> Option<String> {
    spec.lines()
        .find_map(|line| line.strip_prefix(&format!("{name}: ")))
        .map(|value| value.trim().trim_matches('"').to_owned())
}

/// `name`, if it is one to look up: a host name of letters, digits,
/// hyphens and dots, as DNS takes, and nothing that names a file or holds
/// a space.
pub fn host(name: &str) -> Result<&str, String> {
    let plain = !name.is_empty()
        && name.len() <= 253
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
        });
    if plain {
        Ok(name)
    } else {
        Err(format!("{name:?} isn't a name to look up"))
    }
}

/// A lookup's answer, and each field it may hold.
pub const ANSWER: Described = Described::new_answer(
    NAME_STATE,
    "what a lookup found: the name's addresses, or why it failed",
    &[
        Observed {
            name: "phase",
            shape: Shape::Choice(&["running", "done", "failed"]),
            nature: Nature::Fact,
            description: "running while it looks, then done, or failed",
        },
        Observed {
            name: "reason",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "why it failed",
        },
        Observed {
            name: "address",
            shape: Shape::List(&Shape::Text),
            nature: Nature::Fact,
            description: "one of the name's addresses, a line each",
        },
        Observed {
            name: "requester",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "who asked",
        },
        Observed {
            name: "source",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the lookup asked for",
        },
    ],
);

/// The answer to a lookup that found `found`, as the lines of its state
/// before the two that say who asked and why it is there: done, with each
/// address, or failed, with the reason.
pub fn answer(found: Result<Vec<IpAddr>, String>, requester: &str, source: &str) -> store::Written {
    match found {
        Ok(mut addresses) => {
            addresses.sort();
            addresses.dedup();
            // Each field named through the answer's schema: a misspelled
            // one doesn't build.
            let lines: Vec<_> = addresses
                .iter()
                .map(|address| (config::field!(ANSWER, "address"), address.to_string()))
                .collect();
            ANSWER.write_answer("done", &lines, requester, source)
        }
        Err(why) => ANSWER.write_failed(&why, requester, source),
    }
}
