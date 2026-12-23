// SPDX-License-Identifier: MPL-2.0

//! The hello plugin's config: the one kind it owns, `Greeting`, its
//! schema, and the greeting worked out from it. None of it needs a node,
//! so it builds and is tested on any computer; the plugin itself, in
//! `main.rs`, publishes the greeting.

use config::{
    Document,
    owner::Owner,
    schema::{Field, Shape},
};

/// The namespace the plugin owns, which its declaration names.
pub const NAMESPACE: &str = "hello";

/// The one config kind: a node has one greeting, so it has no name.
pub const GREETING: &str = "hello.Greeting.v1";

/// The greeting's observed state.
pub const GREETING_STATE: &str = "hello.Greeting.v1.state";

/// Who is greeted when no document says.
pub const DEFAULT: &str = "world";

pub const GREETING_SPEC: Shape = Shape::Map(&[Field {
    name: "to",
    shape: Shape::Text,
    required: true,
    description: "who to greet; without this document, the world",
}]);

/// The owner of the `hello` namespace: it judges every `Greeting` against
/// the schema, and publishes the schema for clients such as ouro.
pub fn owner() -> Owner {
    Owner::new(
        &NAMESPACE_DESCRIBED,
        &[const {
            config::schema::Kind::new(
                GREETING,
                "the greeting the hello example says",
                &GREETING_SPEC,
            )
        }],
    )
}

/// Who the `Greeting` document says to greet, if there is one.
pub fn to(documents: &[Document]) -> Option<String> {
    let document = documents.iter().find(|d| d.kind == "Greeting")?;
    document.spec.get("to")?.as_str().map(str::to_owned)
}

/// The greeting's state, as `key=value` lines, ending with its cause: the
/// document, or `kernel` when no document set it.
pub fn state(to: Option<&str>) -> store::Written {
    let text = config::field!(GREETED, "text");
    match to {
        Some(to) => GREETED.write(
            &[(text, format!("Hello, {to}!"))],
            &format!("{NAMESPACE}/{GREETING}/{}", config::ONLY),
        ),
        None => GREETED.write(&[(text, format!("Hello, {DEFAULT}!"))], "kernel"),
    }
}

/// Its state, described: what it is, and each field. The text changes only
/// when the config does, so it is a fact.
pub const GREETED: config::schema::Described = config::schema::Described::new(
    GREETING_STATE,
    "the greeting the hello example says, as its document asks",
    &[config::schema::Observed {
        name: "text",
        shape: Shape::Text,
        nature: config::schema::Nature::Fact,
        description: "the greeting",
    }],
);

/// Its namespace, described.
pub const NAMESPACE_DESCRIBED: config::schema::Namespace =
    config::schema::Namespace::new(NAMESPACE, "the hello example's greeting");

#[cfg(test)]
mod tests;
