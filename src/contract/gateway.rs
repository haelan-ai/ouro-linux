// SPDX-License-Identifier: MPL-2.0

//! The contract between programs on a node.
//!
//! Start with [record] for identity, [foundation] for the meanings a
//! writer can declare and [configuration] for the roles a release assigns.
//! Ouro supplies the record types and the language used to check schemas.
//! The protocol connects that language to declarations and history.
//! The state service establishes who is calling and holds the live store.

pub use systems::{
    client,
    engine::{
        Engine, admission as review, hosted, publication, records, recovery, request, upgrade,
    },
    foundation::record,
    library,
    ring::{authority, disclosure, enforcement},
};
pub mod configuration;
pub mod foundation;
pub mod history;
pub mod names;
mod sha256;

pub use sha256::sha256;
