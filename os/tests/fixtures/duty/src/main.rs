// SPDX-License-Identifier: MPL-2.0

//! Test program the fixture extension carries, at `/bin/duty` in it, for
//! acting for a document (`store::server::OnBehalf::Document`). It owns the
//! `duty` namespace: its one kind, `duty.Duty.v1`, marks its `intents`
//! field `grants: x`, and it offers two intents, `duty.Ping.v1` and
//! `duty.Pong.v1`, each answered at once. Once a Duty document named `d`
//! is applied, signed, it acts for it: it asks for each intent once and
//! says what the store did. What it may ask for is the document's, never
//! this program's. In test images only.

use std::{thread, time::Duration};

use config::{
    owner::Owner,
    schema::{Field, Kind, Namespace, Shape},
};
use store::{Collection, Event, Key, SOCKET, client::Client, server::OnBehalf};

const NAMESPACE: &str = "duty";
/// The intents it offers, and the one a document names.
const INTENTS: [&str; 2] = ["duty.Ping.v1", "duty.Pong.v1"];
/// The document it acts for.
const DOCUMENT: (&str, &str, &str) = ("duty", "duty.Duty.v1", "d");
/// How long the store keeps an intent.
const LIFETIME: Duration = Duration::from_secs(60 * 60);

/// A duty: what a document of it lets this program ask for.
static DUTY: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "the duty",
    },
    Field {
        name: "intents",
        shape: Shape::List(&Shape::Text),
        required: false,
        description: "the intents, by type, the duty program may ask for while it acts for this duty",
    },
]);
static KINDS: [Kind; 1] = [Kind::new(
    "duty.Duty.v1",
    "a duty: the intents the duty fixture may ask for when it acts for it",
    &DUTY,
)
.granting(&["intents"])];

/// An intent's fields: none but a note.
static ASK: Shape = Shape::Map(&[Field {
    name: "note",
    shape: Shape::Text,
    required: false,
    description: "anything",
}]);

/// An answer's fields.
const ANSWER: &[config::schema::Observed] = &[
    config::schema::Observed {
        name: "phase",
        shape: Shape::Choice(&["running", "done", "failed"]),
        nature: config::schema::Nature::Fact,
        description: "done at once",
    },
    config::schema::Observed {
        name: "reason",
        shape: Shape::Text,
        nature: config::schema::Nature::Fact,
        description: "why it failed",
    },
    config::schema::Observed {
        name: "requester",
        shape: Shape::Text,
        nature: config::schema::Nature::Fact,
        description: "who asked",
    },
];
/// Each intent's answer, described, in the order of [`INTENTS`].
const ANSWERS: [config::schema::Described; 2] = [
    config::schema::Described::new_answer(
        "duty.Ping.v1.state",
        "a ping asked for, answered at once",
        ANSWER,
    ),
    config::schema::Described::new_answer(
        "duty.Pong.v1.state",
        "a pong asked for, answered at once",
        ANSWER,
    ),
];

fn main() {
    thread::spawn(|| {
        loop {
            if let Err(err) = own() {
                println!("duty: owning its namespace failed: {err}; again in a second");
            }
            thread::sleep(Duration::from_secs(1));
        }
    });
    thread::spawn(|| {
        loop {
            if let Err(err) = answer() {
                println!("duty: answering its intents failed: {err}; again in a second");
            }
            thread::sleep(Duration::from_secs(1));
        }
    });
    let key = Key::new(DOCUMENT.0, DOCUMENT.1, DOCUMENT.2);
    loop {
        if let Ok(mut store) = Client::connect(SOCKET)
            && let Ok(Some(_)) = store.get(&key)
        {
            for intent in INTENTS {
                let text = config::record_document(
                    intent,
                    config::yaml::Value::Map(vec![(
                        "note".into(),
                        config::yaml::Value::Scalar(format!("for {key}")),
                    )]),
                );
                let said = match store.apply_for(&text, &OnBehalf::Document(key.clone())) {
                    Ok((true, _)) => "taken".to_owned(),
                    Ok((false, verdicts)) => format!(
                        "refused: {}",
                        verdicts
                            .iter()
                            .filter_map(|v| v.rejection.clone())
                            .collect::<Vec<_>>()
                            .join("; ")
                    ),
                    Err(err) => format!("refused: {err}"),
                };
                println!("duty: acting for {key}, {intent} {said}");
            }
            break;
        }
        thread::sleep(Duration::from_secs(1));
    }
    loop {
        thread::park();
    }
}

fn duty_owner() -> Owner {
    Owner::new(
        &Namespace::new(
            NAMESPACE,
            "the duty fixture's: duties, and the intents they grant",
        ),
        &KINDS,
    )
}

/// Owns `duty`: judges its documents against the kind, and publishes it.
fn own() -> Result<(), Box<dyn std::error::Error>> {
    let owner = duty_owner();
    let mut store = Client::connect(SOCKET)?;
    owner.claim(&mut store)?;
    loop {
        owner.run(&mut store, |_| Ok(()))?;
        thread::sleep(Duration::from_millis(200));
    }
}

/// Offers both intents and answers each at once: done.
fn answer() -> Result<(), Box<dyn std::error::Error>> {
    let mut writer = Client::connect(SOCKET)?;
    let intents: Vec<Collection> = INTENTS
        .iter()
        .map(|intent| Collection::new(NAMESPACE, intent))
        .collect();
    let schema = config::schema::published(&ASK, "an intent for the duty fixture; it does nothing");
    for (intent, answer) in intents.iter().zip(&ANSWERS) {
        writer.claim_request(intent, LIFETIME, &schema, answer.r#type())?;
        writer.claim_described(
            &[Collection::new(NAMESPACE, answer.r#type())],
            &answer.published(&[], &[]),
        )?;
    }
    let mut watch = Client::connect(SOCKET)?.watch_all()?;
    loop {
        let Event::Created(intent) = watch.next_event()? else {
            continue;
        };
        let Some(at) = intents
            .iter()
            .position(|collection| *collection == intent.key.collection())
        else {
            continue;
        };
        let requester = store::Read::of(&intent.spec)
            .get("requester")
            .unwrap_or("someone")
            .to_owned();
        let key = Key::new(NAMESPACE, ANSWERS[at].r#type(), &intent.key.id);
        let source = format!("{NAMESPACE}/{}/{}", intent.key.r#type, intent.key.id);
        writer.create(
            key,
            ANSWERS[at].write_answer("done", &[], &requester, &source),
        )?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duty_kind_claims_with_its_schema_and_grants_mark() {
        let store = store::Store::new();
        let w = store.writer();
        let intents = duty_owner().intents();
        assert_eq!(intents.len(), 1);
        for (collection, schema) in intents {
            store
                .claim_intent(w, std::slice::from_ref(&collection), None, &schema)
                .unwrap();
            let key = Key::new(
                collection.namespace(),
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
            assert!(published.contains("grants: x\n"), "{published}");
            store::described::published(&published).unwrap();
        }
    }
}
