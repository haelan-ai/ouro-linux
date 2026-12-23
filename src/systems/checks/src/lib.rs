// SPDX-License-Identifier: MPL-2.0

//! Live checks: questions a plugin answers about the node now, asked
//! without changing anything, for an agent above all, which otherwise
//! knows only what the node has recorded. Each is an intent with a
//! lifetime, of a kind its plugin owns, such as `network.Resolve.v1.check` or
//! `time.Query.v1.check`. Its answer, in `<kind>.result/<id>`, is
//! `phase=running` at once, then `done` with what was found, or `failed`
//! with `reason=`, and always the `requester=` and the `source=` that
//! asked. Running one needs `x` on its kind, as any intent does.
//!
//! A plugin lists its checks, each with its spec's fields, what it does,
//! its answer's fields and how it answers, and [`run`] takes each kind's
//! intents on a thread of its own, forever. Each kind publishes its spec's
//! schema, so a client can build the document, and its answer's, so a
//! reader knows each field, as every other kind does.

use std::{error::Error, path::Path, thread, time::Duration};

use config::schema::Observed;
use store::{Collection, Event, Key, client::Client};

/// How long the store keeps a check and its answer.
pub const LIFETIME: Duration = Duration::from_secs(5 * 60);

/// A check's spec, a field at a time.
pub type Fields<'a> = &'a dyn Fn(&str) -> Option<String>;

/// What a live check is, apart from how it's answered: its kind, its
/// spec's fields, what it does, and its answer's fields. A plugin's
/// library holds these, so anything that builds on any host, such as a
/// harness, reads a check's schema as its plugin publishes it.
pub struct About {
    pub kind: &'static str,
    pub shape: &'static Shape,
    pub description: &'static str,
    /// Its answer, `<kind>.result`, described.
    pub answers: config::schema::Described,
}

impl About {
    /// Its spec's schema, as it publishes it after its class and lifetime.
    pub fn schema(&self) -> String {
        config::schema::published(self.shape, self.description)
    }
}

/// A live check: what it is, and how it's answered from its spec's fields.
/// The answer is its fields, each named through its answer's schema, or why it failed; the store is
/// there for a check that reads records.
pub struct Check {
    pub about: &'static About,
    pub answer: fn(Fields<'_>, &mut Client) -> Result<Answer, String>,
}

/// Takes every check's intents in `namespace`, each on a thread of its
/// own, forever: a failed connection to the store is tried again a second
/// later.
pub fn run(socket: &'static Path, namespace: &'static str, checks: &'static [Check]) {
    for check in checks {
        thread::spawn(move || {
            loop {
                if let Err(err) = take(socket, namespace, check) {
                    println!(
                        "{namespace}: taking {} failed: {err}; again in a second",
                        check.about.kind
                    );
                }
                thread::sleep(Duration::from_secs(1));
            }
        });
    }
}

fn take(socket: &Path, namespace: &str, check: &Check) -> Result<(), Box<dyn Error>> {
    let about = check.about;
    let mut writer = Client::connect(socket)?;
    writer.claim_request(
        &Collection::new(namespace, about.kind),
        LIFETIME,
        &about.schema(),
        about.answers.r#type(),
    )?;
    let states = about.answers.r#type();
    writer.claim_unmarked_described(
        &[Collection::new(namespace, states)],
        &about.answers.published(&[], &[]),
    )?;
    let mut watch = Client::connect(socket)?.watch(&Collection::new(namespace, about.kind))?;
    loop {
        let Event::Created(intent) = watch.next_event()? else {
            continue;
        };
        let spec = String::from_utf8_lossy(&intent.spec).into_owned();
        let field = |name: &str| field(&spec, name);
        let requester = field("requester").unwrap_or_else(|| "someone".to_owned());
        let key = Key::new(namespace, states, &intent.key.id);
        let source = format!("{namespace}/{}/{}", about.kind, intent.key.id);
        let answers = &about.answers;
        // The first answer is the apply's verdict: at once.
        let running = writer.create(
            key.clone(),
            answers.write_answer("running", &[], &requester, &source),
        )?;
        let result = match (check.answer)(&field, &mut writer) {
            Ok(found) => answers.write_answer("done", &found, &requester, &source),
            Err(why) => answers.write_failed(&why, &requester, &source),
        };
        println!(
            "{namespace}: {requester} asked {} {}: {}",
            about.kind,
            intent.key.id,
            result.text().replace('\n', ", ")
        );
        writer.update(&key, running.version, result)?;
    }
}

/// A field of a spec, as the intake stored it: `name: value`, a scalar.
pub fn field(spec: &str, name: &str) -> Option<String> {
    spec.lines()
        .find_map(|line| line.strip_prefix(&format!("{name}: ")))
        .map(|value| value.trim().trim_matches('"').to_owned())
}

/// A check's answer, described: its type, `<kind>.result`, what it is, and
/// its fields, the ones every answer has, `phase`, `reason`, `requester`
/// and `source`, then its own, each a `(name, shape, nature, description)`.
#[macro_export]
macro_rules! answers {
    ($type:expr, $about:expr, $(($name:expr, $shape:expr, $nature:ident $(($meaning:expr, $comparison:expr))?, $description:expr)),* $(,)?) => {
        $crate::Described::new_answer($type, $about, &[
            $crate::observed("phase", $crate::Shape::Text, $crate::Nature::Fact,
                "running while it's asked, then done or failed"),
            $crate::observed("reason", $crate::Shape::Text,
                $crate::Nature::Defined($crate::standard::EXPLANATION, $crate::Comparison::Sample),
                "why it failed, when it did"),
            $crate::observed("requester", $crate::Shape::Text, $crate::Nature::Fact,
                "who asked"),
            $crate::observed("source", $crate::Shape::Text, $crate::Nature::Fact,
                "the check that asked, as namespace/kind/id"),
            $($crate::observed($name, $shape, $crate::Nature::$nature $(($meaning, $comparison))?, $description)),*
        ])
    };
}

pub use config::foundation::{Comparison, standard};
pub use config::schema::{Described, Nature, Shape};

/// A check's answer: its fields, each named through its answer's schema.
pub type Answer = Vec<(config::schema::Name, String)>;

/// One answer field.
pub const fn observed(
    name: &'static str,
    shape: Shape,
    nature: Nature,
    description: &'static str,
) -> Observed {
    Observed {
        name,
        shape,
        nature,
        description,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spec_s_fields_are_read_as_the_intake_stored_them() {
        let spec = "host: example.com\nport: 443\nrequester: \"agent\"\n";
        assert_eq!(field(spec, "host").as_deref(), Some("example.com"));
        assert_eq!(field(spec, "port").as_deref(), Some("443"));
        assert_eq!(field(spec, "requester").as_deref(), Some("agent"));
        assert_eq!(field(spec, "hostname"), None);
    }
}
