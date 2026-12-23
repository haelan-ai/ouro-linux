// SPDX-License-Identifier: MPL-2.0

//! Ouro describes systems and governs their changes.
//!
//! Imagine two meters reporting for the same room. Which one may speak for
//! it now? A useful answer needs three things. We need a language to
//! describe the meters, rules about who may report, and a way to apply
//! those rules when the spare replaces the original.
//!
//! Ouro calls these the Foundation, the Ring and the Engine. They work
//! with records. Each record has an address and a set of named fields.
//! A schema says which fields belong there and what each one means.
//! A grant gives a participant a specific permission. A credential is
//! the value that participant presents so the Engine can recognize it.
//!
//! Follow one proposal from the outside in.
//!
//! 1. The [Foundation] supplies a language. Read [standard::library] for
//!    the meanings the program ships with, then [Schema] for the contract
//!    a writer must satisfy. A description has no power to approve itself.
//! 2. The host is the surrounding program that starts Ouro and supplies
//!    credentials and evidence. Its image is the sequence of program bytes
//!    it presents for measurement. [VerifiedImage] records a digest match.
//!    The host remains responsible for the source of the expected digest.
//! 3. [Engine::bootstrap] starts with the standard vocabulary alone.
//!    [Engine::launch] also accepts a [VerifiedRelease] with additional
//!    libraries, schemas and participants. Both run the same startup code.
//! 4. [Engine::apply] takes a [Change] and the participants asking for it.
//!    The [Ring] borrows the state as it stands. Only an admitted decision
//!    can advance that state. Each attempt leaves an [Event].
//! 5. [Engine::claim] returns a [Writer] for one generation of an exclusive
//!    collection. [Writer::apply] uses the same intake. Follow the check
//!    through `Ring::may_operate` and the live record through [Ring::view].
//! 6. [Ring::watch] captures what a particular reader can see. [Watch::poll]
//!    compares that snapshot with a new one. Follow [Ring::status] through
//!    withdrawal, finalization and removal to see why a stored record might
//!    disappear from live readings before it leaves the store.
//!
//! 7. A [Client] asks a system what it may see. [Ring::client] gives a
//!    reader the same questions it could ask over a connection, without
//!    handing it the Engine, a writer handle or another participant's grants.
//! 8. [client::watch::Observe] distinguishes a sample of current conditions
//!    from ordered delivery. Read [client::watch::Samples] to follow a
//!    greenhouse visit or [client::watch::Stream] to follow a connection.
//! 9. [Engine::submitter] takes a proposal. [client::submission::Decision]
//!    tells the caller what was accepted. [Ring::outcome] follows the work.
//! 10. [Ring::navigation] follows disclosed relationships in both directions.
//!     [Navigation::why] identifies the decision behind one live reading.
//! 11. [Ring::statement] reads one disclosed field at a specific revision.
//!     [Ring::evidence] relates an observation to a claim. [Ring::assess]
//!     checks which citations still hold under the reader's current grants.
//!
//! The Foundation describes the Ring. The Ring governs the Foundation.
//! An engine is itself a system described in that language. For a concrete
//! example start at `examples/greenhouse/main.rs` and run `make greenhouse`.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod client;
pub mod engine;
pub mod foundation;
pub mod ring;

pub use client::Client;
pub use client::navigation::Navigation;
pub use engine::request::{Reply, Stage as RequestStage};
pub use engine::{
    Cause, Claim, Engine, Event, Identity, Launch, Outcome, Phase, Release, Status,
    VerifiedRelease, Version, Writer,
};
pub use foundation::{
    Address, Assessment, Bearing, Behavior, Category, Comparison, Counter, CounterSample,
    Definition, Evidence, Form, Foundation, Key, Record, Schema, Shape, Statement, Value, standard,
};
pub use ring::{Change, Notice, Reading, Refusal, Right, Ring, VerifiedImage, View, Watch};
