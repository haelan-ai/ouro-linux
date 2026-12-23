// SPDX-License-Identifier: MPL-2.0

//! Generate rows using only the public API. Lean independently evaluates
//! the same inputs. A test fixture supplies image bytes for the model runs.
//!
//! Run `make compare`. Each module builds a small experiment from scratch, asks
//! Ouro what happened and prints one line per case. A separate Lean program
//! computes the expected answers. The Makefile compares the files, including
//! headers and every row. No Rust example reads a Lean result.
//!
//! Start with transitions.rs for two requests against a single setting, then
//! ownership.rs for two writers competing over one instrument.
mod adequacy;
mod authority;
mod connection;
mod discovery;
mod distinction;
mod document;
mod enforcement;
mod evidence;
mod experiment;
mod handoff;
mod intake;
mod inventory;
mod investigation;
mod library;
mod lifecycle;
mod live;
mod mutation;
mod navigation;
mod ownership;
mod prediction;
mod projection;
mod publication;
mod purpose;
mod query;
mod rate;
mod recovery;
mod release;
mod reservation;
mod review;
mod schema;
mod submission;
mod systems;
mod transitions;
mod upgrade;
mod viability;
mod watch;

use ouro::{Address, Change, Engine, Identity, Record, Right, Schema, Shape, Value, VerifiedImage};

const NODE: &str = "sample.Part.v1.state";
// A fixed fingerprint of the three bytes "abc" makes startup repeatable across
// machines. The greenhouse example separately checks its executable.
const ABC: [u8; 32] = [
    0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23,
    0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
];

// The systems and transition cases both need a set of links and a value whose
// visibility can be tested independently of those links.
fn part(key: &Address, members: Vec<Address>, flag: Value) -> Record {
    Record::new(key.clone())
        .with("members", Value::Members(members.into_iter().collect()))
        .with("report", flag)
}

fn grant(engine: &mut Engine, owner: &Identity, who: &Identity, right: Right) {
    engine
        .apply(&[owner], Change::Grant(who.name().into(), right))
        .unwrap();
}

// Both discovery studies enroll an investigator with no ambient
// access. Reading a state statement requires its meanings too.
fn grant_statement_terms(
    engine: &mut Engine,
    owner: &Identity,
    reader: &Identity,
    forms: &[ouro::Form],
) {
    use ouro::{Key, standard};
    let terms = [
        standard::key("state"),
        standard::key("change"),
        standard::fact(),
    ];
    for term in terms
        .into_iter()
        .chain(forms.iter().copied().map(Key::from))
    {
        grant(engine, owner, reader, Right::See(term.address()));
        grant(engine, owner, reader, Right::Inspect(term.address()));
    }
    grant(
        engine,
        owner,
        reader,
        Right::Link(
            standard::key("change").address(),
            standard::fact().address(),
        ),
    );
}

// The pump and soil experiments share a command. They model different
// physical effects after the Engine accepts it.
const DOSE: &str = "garden.Dose.v1.state";

fn irrigation() -> (Engine, Identity, Identity) {
    let (mut engine, owner) =
        Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
    let grower = engine.enroll(&owner, "irrigation").unwrap();
    let schema = Schema::new(DOSE, "Water requested today.").field("amount", Shape::Count);
    engine.apply(&[&owner], Change::Define(schema)).unwrap();
    (engine, owner, grower)
}

// Create every member with an empty link set first. This lets the examples connect
// any pair of existing records later, including cycles. Only the steward receives
// these setup grants.
fn setup(keys: &[Address]) -> (Engine, Identity) {
    let (mut engine, owner) =
        Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
    let schema = Schema::new(NODE, "A member with a private report.")
        .field("members", Shape::Members)
        .field("report", Shape::Flag);
    engine.apply(&[&owner], Change::Define(schema)).unwrap();
    for key in keys {
        for right in [Right::See(key.clone()), Right::Operate(key.clone())] {
            grant(&mut engine, &owner, &owner, right);
        }
        for to in keys {
            grant(
                &mut engine,
                &owner,
                &owner,
                Right::Link(key.clone(), to.clone()),
            );
        }
        engine
            .apply(
                &[&owner],
                Change::put(part(key, vec![], Value::Flag(false))),
            )
            .unwrap();
    }
    (engine, owner)
}

// The Makefile selects one experiment per process. Printing only the table on
// standard output lets a reader locate the first differing case.
fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("adequacy") => adequacy::compare(),
        Some("investigation") => investigation::compare(),
        Some("experiment") => experiment::compare(),
        Some("prediction") => prediction::compare(),
        Some("discovery") => discovery::compare(),
        Some("distinction") => distinction::compare(),
        Some("viability") => viability::compare(),
        Some("purpose") => purpose::compare(),
        Some("recovery") => recovery::compare(),
        Some("projection") => projection::compare(),
        Some("mutation") => mutation::compare(),
        Some("authority") => authority::compare(),
        Some("systems") => systems::compare(),
        Some("engine") => transitions::compare(),
        Some("schema") => schema::compare(),
        Some("enforcement") => enforcement::compare(),
        Some("query") => query::compare(),
        Some("document") => document::compare(),
        Some("evidence") => evidence::compare(),
        Some("navigation") => navigation::compare(),
        Some("conditions") => watch::conditions(),
        Some("connection") => connection::compare(),
        Some("inventory") => inventory::compare(),
        Some("reservation") => reservation::compare(),
        Some("handoff") => handoff::compare(),
        Some("upgrade") => upgrade::compare(),
        Some("publication") => publication::compare(),
        Some("review") => review::compare(),
        Some("submission") => submission::compare(),
        Some("watch") => watch::compare(),
        Some("live") => live::compare(),
        Some("intake") => intake::compare(),
        Some("library") => library::compare(),
        Some("counter") => rate::pairs(),
        Some("rate") => rate::compare(),
        Some("ownership") => ownership::compare(),
        Some("lifecycle") => lifecycle::compare(),
        Some("release") => release::compare(),
        _ => panic!(
            "choose adequacy, conditions, connection, counter, discovery, distinction, document, enforcement, evidence, experiment, handoff, inventory, investigation, library, lifecycle, live, navigation, ownership, prediction, query, rate, release, reservation, publication, purpose, review, submission, systems, upgrade, viability, watch or engine"
        ),
    }
}
