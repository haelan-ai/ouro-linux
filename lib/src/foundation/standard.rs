// SPDX-License-Identifier: MPL-2.0

//! The release vocabulary and system schemas. Start at [library] to follow
//! the terms in admission order, or [system] to describe a group of records.
mod facets;
mod measurements;
mod questions;
mod rules;
mod statements;

use super::{Address, Definition, Key, Record, Schema, Shape, Value};
pub use facets::{behavior, facet};
pub use measurements::{count, fact, measurement, percent};

/// Describes a type, including the type of this description.
pub const SCHEMA: &str = "foundation.Schema.v1.definition";
/// Groups records under a shared purpose.
pub const SYSTEM: &str = "foundation.System.v1.configuration";
/// The standard publisher's collection of versioned terms.
pub const DEFINITION: &str = "foundation.Definition.v1.definition";
/// The current writer and generation of an exclusively written collection.
pub const OWNERSHIP: &str = "foundation.Ownership.v1.state";

/// The ownership record for one complete, versioned type.
pub fn ownership(collection: &str) -> Address {
    Address::new(OWNERSHIP, collection)
}

/// Identifies the image checked during startup.
pub const MEASUREMENT: &str = "foundation.Image.v1.telemetry";

/// The first edition of a standard term. Use [fact] for its second edition.
pub fn key(name: &str) -> Key {
    Key::new("foundation", name, 1)
}

/// In dependency order. Every entry passes through the Engine's ordinary
/// publication checks, including the rules that describe the Ring.
pub fn library() -> Vec<Definition> {
    // The order is part of the declaration. For example, the evidence view relies
    // on the rule for traceability. An invalid order is rejected at the same
    // intake that checks a contributed library.
    terms::ALL
        .iter()
        .map(|term| term.candidate().expect("valid standard declaration"))
        .collect()
}

/// Constant declarations for programs that describe fields at compile time.
/// The Engine and every adapter consume these exact same records.
pub mod terms {
    pub use super::{facets::*, measurements::*, questions::*, rules::*, statements::*};

    /// Every definition in prerequisite order.
    pub const ALL: &[crate::foundation::declaration::Definition] = &[
        DESCRIBE,
        GRANT,
        INTAKE,
        RECORD,
        MEASURE,
        TRACE,
        CONFIGURATION,
        EFFECTIVE,
        STATE,
        TELEMETRY,
        CONDITION,
        CHECK,
        ACTION,
        RESULT,
        DEFINITION,
        SECRET,
        ADMISSION,
        DELEGATION,
        AUDIT,
        EVIDENCE,
        ACTUAL,
        POSSIBLE,
        PURPOSE,
        PERMITTED,
        FACT,
        READING,
        COUNT,
        IDENTIFIER,
        ADDRESS,
        EXPLANATION,
        STATUS,
        CHANGE,
        SAMPLE,
        RATIO,
        PERCENT,
        OBSERVATION,
        ASSERTION,
        HYPOTHESIS,
    ];
}

// A reader asks the schema of a schema how to interpret its fields. This finite
// layout supplies the starting point. Its own record has to match it during
// startup.
pub(crate) fn schema() -> Schema {
    Schema::new(
        SCHEMA,
        "The fields, constraints and meanings of one versioned record type.",
    )
    .managed()
    .fact("description", Shape::Text, key("explanation"))
    .fact("managed", Shape::Flag, fact())
    .fact("exclusive", Shape::Flag, fact())
    .fact("persistent", Shape::Flag, fact())
    .fact("reserved", Shape::Flag, fact())
    .fact("versioned", Shape::Flag, fact())
    .fact("fresh_ticks", Shape::Count, fact())
    .field("fields", Shape::Layout)
    .field("counters", Shape::Counters)
    .fact("behavior", Shape::Text, key("identifier"))
    .field("references", Shape::References)
}

// The Engine uses these schemas to describe itself and the decisions it makes.
// The managed flag keeps the image evidence and writer directory under the control
// of the interpreter.
pub(crate) fn systems() -> [Schema; 3] {
    [
        Schema::new(SYSTEM, "A purpose and a set of participating records.")
            .fact("purpose", Shape::Text, fact())
            .field("members", Shape::Members),
        Schema::new(
            OWNERSHIP,
            "The current writer of this collection. An empty writer means vacant.",
        )
        .managed()
        .fact("writer", Shape::Text, key("identifier"))
        .fact("generation", Shape::Count, key("identifier")),
        Schema::new(
            MEASUREMENT,
            "Digest of the image supplied by the host at startup.",
        )
        .managed()
        .fact("sha256", Shape::Text, key("identifier"))
        .fact("composition", Shape::Text, key("identifier")),
    ]
}

/// Describe a system using the same fields as the Engine's own record.
/// Each member must already exist when the Engine admits the proposal.
pub fn system(id: &str, purpose: &str, members: impl IntoIterator<Item = Address>) -> Record {
    Record::new(Address::new(SYSTEM, id))
        .with("purpose", Value::Text(purpose.into()))
        .with("members", Value::Members(members.into_iter().collect()))
}
