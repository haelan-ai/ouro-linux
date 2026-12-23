// SPDX-License-Identifier: MPL-2.0

//! Test program for the controller runtime.
//!
//! A controller that mirrors each `fixture.Input.v1` record into a
//! `fixture.Output.v1` of the same ID, its text upper-cased. It holds a
//! finalizer on each input, so when one is deleted it removes the output
//! first and only then lets the input go. It also deletes outputs whose
//! input is gone some other way. The client test program changes inputs and
//! checks that the outputs follow. And it keeps one record with a
//! sensitive field, `fixture.Secret.v1.state/default`, whose `token` is
//! [`TOKEN`], for checks that every reader is shown it masked; and owns a
//! config kind with one, `fixture.Credential.v1` (`name`, and `token`,
//! sensitive), for checks that an apply and a read keep it masked, and
//! `fixture.Remark.v1`, whose plain `token` must read as it is.

use std::{error::Error, path::Path};

use controller::Controller;
use store::{Collection, Key, Phase, SOCKET, client::Client};

const NAMESPACE: &str = "fixture";
const INPUT: &str = "fixture.Input.v1";
const OUTPUT: &str = "fixture.Output.v1";

/// A state type with a sensitive field, and its one record's value.
const SECRET: &str = "fixture.Secret.v1.state";
pub const TOKEN: &str = "correct horse battery staple";

/// The finalizer mirror holds on each input.
const FINALIZER: &str = "mirror";

/// Its copy of an input, described: the input's bytes, as they are.
const OUTPUTS: config::schema::Described = config::schema::Described::new(
    OUTPUT,
    "the mirror fixture's copy of an input, its bytes as they are",
    &[],
);

/// Its token, described.
const SECRETS: config::schema::Described = config::schema::Described::new(
    SECRET,
    "a token the mirror fixture keeps, for checking that it's shown masked",
    &[config::schema::Observed {
        name: "token",
        shape: config::schema::Shape::Sensitive,
        nature: config::schema::Nature::Fact,
        description: "a token, for checking that it's shown masked",
    }],
);

struct Mirror;

impl Controller for Mirror {
    fn name(&self) -> &str {
        "mirror"
    }

    fn inputs(&self) -> Vec<Collection> {
        vec![Collection::new(NAMESPACE, INPUT)]
    }

    fn described(&self) -> Vec<(Collection, String)> {
        vec![
            (
                Collection::new(NAMESPACE, OUTPUT),
                OUTPUTS.published(&[], &[]),
            ),
            (
                Collection::new(NAMESPACE, SECRET),
                SECRETS.published(&[], &[]),
            ),
        ]
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        let secret = Key::new(NAMESPACE, SECRET, "default");
        if store.get(&secret)?.is_none() {
            store.create(secret, written_secret())?;
        }
        let inputs = store.list(&Collection::new(NAMESPACE, INPUT))?;

        for input in &inputs {
            let key = Key::new(NAMESPACE, OUTPUT, &input.key.id);

            if input.phase == Phase::Deleting {
                if let Some(output) = store.get(&key)? {
                    store.delete(&key, output.version)?;
                }
                store.finish_at(input, FINALIZER)?;
                continue;
            }

            store.hold_at(input, FINALIZER)?;
            let spec = input.spec.to_ascii_uppercase();
            match store.get(&key)? {
                None => drop(store.create(key, store::Written::sent(spec))?),
                Some(output) if output.spec != spec => {
                    drop(store.update(&key, output.version, store::Written::sent(spec))?);
                }
                Some(_) => {}
            }
        }

        for output in store.list(&Collection::new(NAMESPACE, OUTPUT))? {
            if !inputs.iter().any(|input| input.key.id == output.key.id) {
                store.delete(&output.key, output.version)?;
            }
        }

        Ok(())
    }
}

/// A config kind with a sensitive field: a credential, by name, and its
/// token.
static CREDENTIAL: config::schema::Shape = config::schema::Shape::Map(&[
    config::schema::Field {
        name: "name",
        shape: config::schema::Shape::Text,
        required: true,
        description: "which credential",
    },
    config::schema::Field {
        name: "token",
        shape: config::schema::Shape::Sensitive,
        required: true,
        description: "its token, never shown",
    },
]);

/// A config kind with a plain field of the same name as the credential's
/// sensitive one: a note, by name, and its token, shown as it is.
static NOTE: config::schema::Shape = config::schema::Shape::Map(&[
    config::schema::Field {
        name: "name",
        shape: config::schema::Shape::Text,
        required: true,
        description: "which note",
    },
    config::schema::Field {
        name: "token",
        shape: config::schema::Shape::Text,
        required: true,
        description: "a word, not secret, sharing its name with the credential's token",
    },
]);

fn credential_owner() -> config::owner::Owner {
    config::owner::Owner::new(
        &FIXTURE,
        &[
            const {
                config::schema::Kind::new(
                    "fixture.Credential.v1",
                    "a test credential, with a sensitive field, the mirror fixture owns",
                    &CREDENTIAL,
                )
            },
            const {
                config::schema::Kind::new(
                    "fixture.Remark.v1",
                    "a test remark the mirror fixture owns",
                    &NOTE,
                )
            },
        ],
    )
}

/// Owns `fixture.Credential.v1` and `fixture.Remark.v1`, accepting any
/// that their schemas take.
fn own_credentials() -> Result<(), Box<dyn Error>> {
    let owner = credential_owner();
    let mut store = Client::connect_waiting(SOCKET, std::time::Duration::from_secs(30))?;
    owner.claim(&mut store)?;
    loop {
        owner.run(&mut store, |_| Ok(()))?;
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

fn main() {
    std::thread::spawn(|| {
        if let Err(err) = own_credentials() {
            println!("mirror: owning fixture.Credential.v1 failed: {err}");
        }
    });
    controller::run(Mirror, Path::new(SOCKET))
}

/// The fixture namespace, described.
const FIXTURE: config::schema::Namespace =
    config::schema::Namespace::new(NAMESPACE, "what the test programs write, to check the node");

/// Its secret as it writes it: the token, under its description.
fn written_secret() -> store::Written {
    SECRETS.write(
        &[(config::field!(SECRETS, "token"), TOKEN.to_owned())],
        "kernel",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Its secret passes the store's gate under its own published
    /// description, so `fixture/described` stays met.
    #[test]
    fn its_secret_holds_to_its_description() {
        let store = store::Store::new();
        let writer = store.writer();
        let secrets = Collection::new(NAMESPACE, SECRET);
        store
            .claim_described(writer, &[secrets], &SECRETS.published(&[], &[]))
            .unwrap();
        let key = Key::new(NAMESPACE, SECRET, "default");
        store.create(writer, key.clone(), written_secret()).unwrap();
        let spec = store.get(&key).unwrap().spec;
        assert_eq!(store::Read::of(&spec).get("token"), Some(TOKEN));
    }

    #[test]
    fn mirror_kinds_claim_with_their_schemas() {
        let store = store::Store::new();
        let w = store.writer();
        let intents = credential_owner().intents();
        assert_eq!(intents.len(), 2);
        for (collection, schema) in intents {
            store
                .claim_intent(w, std::slice::from_ref(&collection), None, &schema)
                .unwrap();
            let key = Key::new(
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
}
