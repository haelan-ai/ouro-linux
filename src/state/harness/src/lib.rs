// SPDX-License-Identifier: MPL-2.0

//! A harness for config: it generates documents and applies, judges them
//! the way an owner does, and checks a namespace's model of the node
//! after each one, so an edit that would break a node is found on the host
//! before a node sees it.
//!
//! Nothing in it knows a namespace. An owner hands it its kinds, with their
//! schemas, its rules and its `validate`; the harness draws documents from
//! the schemas, so every field's edges and wrong values come up without
//! anyone listing them. A namespace adds only its model: what its config
//! does to the node, and what must stay true, such as "reachable".
//!
//! - [`rng`]: a small seeded generator. A failing run prints its seed, and
//!   `HARNESS_SEED=<seed>` runs it again; `HARNESS_CASES` sets how many
//!   cases each property gets.
//! - [`sample`]: values from a schema, and sets of documents for an owner.
//! - [`judge`]: an owner's verdict on a namespace's whole config, without a
//!   store.
//! - [`world`]: observed state for expressions to read, which changes.
//! - [`mutate`]: text mutations, for fuzzing parsers.
//! - [`node`]: a node in the test process, with the real intake and the
//!   owner on its own thread, for applies that take a client's whole path.
//! - [`property`]: runs a property over generated cases, and shrinks a
//!   failure to the smallest case that still fails.

pub mod judge;
pub mod mutate;
pub mod node;
pub mod rng;
pub mod sample;
pub mod world;

mod property;
pub use property::{Case, cases, property, property_with};

#[cfg(test)]
mod tests;
