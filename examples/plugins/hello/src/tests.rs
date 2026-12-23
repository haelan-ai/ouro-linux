// SPDX-License-Identifier: MPL-2.0

use harness::{judge::Judge, world::World};

use crate::{owner, state, to};

fn judge() -> Judge {
    Judge {
        owner: owner(),
        validate: |_| Ok(()),
    }
}

/// The example document, as the README applies it, is accepted and greets
/// who it names.
#[test]
fn greeting_yaml_is_accepted() {
    let documents = config::parse(include_str!("../greeting.yaml")).unwrap();
    let accepted = judge().judge(&documents, &World::default()).unwrap();
    assert_eq!(to(&accepted).as_deref(), Some("world"));
    assert_eq!(
        state(to(&accepted).as_deref()).text(),
        "text: Hello, world!\nsource: hello/hello.Greeting.v1/default\n"
    );
}

/// A greeting without `to` is refused, naming the field.
#[test]
fn a_greeting_must_say_who() {
    let documents = config::parse(
        "api:\n  namespace: hello\n  kind: Greeting\n  version: v1\nspec:\n  other: x\n",
    )
    .unwrap();
    let why = judge().judge(&documents, &World::default()).unwrap_err();
    assert!(why.contains("to") || why.contains("other"), "{why}");
}

/// With no document, the plugin greets the world, and says nothing set it.
#[test]
fn without_a_document_it_greets_the_world() {
    assert_eq!(state(None).text(), "text: Hello, world!\nsource: kernel\n");
}

#[test]
fn hello_kind_claims_with_its_schema() {
    let store = store::Store::new();
    let w = store.writer();
    let intents = owner().intents();
    assert_eq!(intents.len(), 1);
    for (collection, schema) in intents {
        store
            .claim_intent(w, std::slice::from_ref(&collection), None, &schema)
            .unwrap();
        let key = store::Key::new(
            &collection.namespace,
            &format!("{}.schema", collection.r#type),
            config::ONLY,
        );
        let published = String::from_utf8(
            store
                .get(&key)
                .expect("schema present right after claim")
                .spec,
        )
        .unwrap();
        assert_eq!(published, format!("class: intent\n{schema}"));
        store::described::published(&published).unwrap();
    }
}
