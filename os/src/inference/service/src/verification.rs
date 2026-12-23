// SPDX-License-Identifier: MPL-2.0

//! The wire contract of the verification worker. The host harness uses
//! the same request and report declarations as the board.

use crate::{SHA256, URL};
use config::schema::{self, Described, Field, Name, Nature, Observed, Shape};
use std::time::Duration;
use store::{Collection, client::Client};
use transformer::fidelity::{Result, suite};

pub const CHECK: &str = "inference.Verify.v1.check";
const LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
const SPEC: Shape = Shape::Map(&[
    Field {
        name: "model",
        shape: Shape::Text,
        required: true,
        description: "a loaded GPU model",
    },
    Field {
        name: "trace",
        shape: Shape::Check(&URL),
        required: true,
        description: "direct public HTTPS address of the OQV1 reference",
    },
    Field {
        name: "sha256",
        shape: Shape::Check(&SHA256),
        required: true,
        description: "expected SHA-256 of the entire reference",
    },
]);

const fn fact(name: &'static str, shape: Shape, description: &'static str) -> Observed {
    Observed {
        name,
        shape,
        nature: Nature::Fact,
        description,
    }
}
const COUNT: Shape = Shape::Integer {
    min: 0,
    max: suite::REQUIRED as i64,
};
pub const ANSWER: Described = Described::new_answer(
    "inference.Verify.v1.result",
    "CPU residuals and logits and GPU logits against the same independent reference",
    &[
        fact(
            "phase",
            Shape::Choice(&["running", "done", "failed"]),
            "only done establishes full coverage",
        ),
        fact("reason", Shape::Text, "first failure or mismatch"),
        fact("requester", Shape::Text, "who requested verification"),
        fact("source", Shape::Text, "the signed check"),
        fact("model", Shape::Text, "loaded model name"),
        fact("sha256", Shape::Text, "requested reference digest"),
        fact(
            "parts",
            Shape::List(&Shape::Text),
            "loaded GGUF digests in order",
        ),
        fact("activity", Shape::Text, "current work"),
        fact(
            "cpu",
            COUNT,
            "predictions checked on the CPU, including all block residuals",
        ),
        fact(
            "gpu",
            COUNT,
            "full vocabulary vectors checked through the CUDA helper",
        ),
        fact(
            "cpu-ties",
            COUNT,
            "CPU winner differences within both margins",
        ),
        fact(
            "gpu-ties",
            COUNT,
            "GPU winner differences within both margins",
        ),
        fact(
            "layer-error",
            Shape::Text,
            "largest normalized CPU residual error",
        ),
        fact(
            "cpu-error",
            Shape::Text,
            "largest normalized CPU logit error",
        ),
        fact(
            "gpu-error",
            Shape::Text,
            "largest normalized GPU logit error",
        ),
        fact(
            "verdict",
            Shape::Choice(&["agree", "near-tie"]),
            "whether every winner matched",
        ),
    ],
);

pub type Fields = Vec<(Name, String)>;

pub fn measurements(s: &suite::Suite) -> Fields {
    let mut fields = vec![
        (config::field!(ANSWER, "cpu"), s.cpu.predictions.to_string()),
        (config::field!(ANSWER, "gpu"), s.gpu.predictions.to_string()),
    ];
    if s.cpu.predictions > 0 {
        fields.extend([
            (config::field!(ANSWER, "cpu-ties"), s.cpu.ties.to_string()),
            (
                config::field!(ANSWER, "layer-error"),
                s.cpu.max_layer.to_string(),
            ),
            (
                config::field!(ANSWER, "cpu-error"),
                s.cpu.max_score.to_string(),
            ),
        ]);
    }
    if s.gpu.predictions > 0 {
        fields.extend([
            (config::field!(ANSWER, "gpu-ties"), s.gpu.ties.to_string()),
            (
                config::field!(ANSWER, "gpu-error"),
                s.gpu.max_score.to_string(),
            ),
        ]);
    }
    fields
}

pub fn claim(writer: &mut Client) -> Result<Collection> {
    let requests = Collection::of(CHECK);
    writer.claim_request(
        &requests,
        LIFETIME,
        &schema::published(
            &SPEC,
            "compare the loaded model on CPU and GPU with a pinned reference trace",
        ),
        ANSWER.r#type(),
    )?;
    writer.claim_unmarked_described(
        &[Collection::of(ANSWER.r#type())],
        &ANSWER.published(&[], &[]),
    )?;
    Ok(requests)
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness::{node::start_plugins, world::World};
    use store::{Event, Key, client::Decision};

    #[test]
    fn trace_fetch_refuses_unsafe_addresses_before_connecting() {
        for url in [
            "http://example.org/file",
            "https://key@host/secret",
            "https://host/file?key",
            "https://host/file#fragment",
            "https://host/\r\n",
        ] {
            assert!(controllers::fetch::direct(url, 1024).is_err());
        }
    }

    #[test]
    fn one_admission_reaches_the_verification_report() -> Result {
        let (mut node, _) = start_plugins(
            "fidelity",
            vec![],
            &World::default(),
            Duration::from_secs(5),
        );
        let mut writer = Client::connect(&node.socket)?;
        let requests = claim(&mut writer)?;
        let binding = node.client.request_binding(&requests)?;
        let mut watch = Client::connect(&node.socket)?.watch(&requests)?;
        assert!(matches!(watch.next_event()?, Event::Snapshot(_)));
        let digest = "a".repeat(64);
        let document = format!(
            "api:\n  namespace: inference\n  kind: Verify\n  version: v1\n  facet: check\nspec:\n  model: tiny\n  trace: https://example.org/tiny\n  sha256: {digest}\n"
        );
        let worker = std::thread::spawn(move || {
            let Event::Created(request) = watch.next_event().unwrap() else {
                panic!("expected a verification")
            };
            let source = request.key.to_string();
            let key = Key::of(ANSWER.r#type(), &request.key.id);
            let running = writer
                .create(key, ANSWER.write_answer("running", &[], "fixture", &source))
                .unwrap();
            (writer, running, source)
        });
        let decision = node
            .client
            .submit_request(&document, &binding, None)
            .unwrap();
        let receipt = match decision {
            Decision::Accepted(a) | Decision::AwaitingPublication(a) => a.receipt,
            Decision::Refused(rows) => panic!("check refused: {rows:?}"),
        };
        let (mut writer, running, source) = worker.join().unwrap();
        assert_eq!(&running.key, receipt.result());
        assert_eq!(
            node.client.outcome(&receipt)?.unwrap().stage.label(),
            "running"
        );
        let mut suite = suite::Suite::default();
        suite.cpu.predictions = suite::REQUIRED;
        let partial = ANSWER.write_answer("running", &measurements(&suite), "fixture", &source);
        let partial = store::Read::of(partial.text().as_bytes());
        assert_eq!(partial.get("cpu-error"), Some("0"));
        assert_eq!(partial.get("gpu-error"), None);
        assert_eq!(partial.get("verdict"), None);
        suite.gpu.predictions = suite::REQUIRED;
        let mut fields = measurements(&suite);
        fields.extend([
            (config::field!(ANSWER, "verdict"), "agree".into()),
            (config::field!(ANSWER, "model"), "tiny".into()),
            (config::field!(ANSWER, "sha256"), digest),
            (config::field!(ANSWER, "parts"), "b".repeat(64)),
            (config::field!(ANSWER, "parts"), "c".repeat(64)),
        ]);
        writer.update(
            &running.key,
            running.version,
            ANSWER.write_answer("done", &fields, "fixture", &source),
        )?;
        let observation = node.client.outcome(&receipt)?.unwrap();
        assert_eq!(observation.stage.label(), "done");
        let record = observation.record.unwrap();
        let fields = store::Read::of(&record.spec);
        assert_eq!(fields.get("cpu"), Some("128"));
        assert_eq!(fields.get("gpu"), Some("128"));
        assert_eq!(fields.get("verdict"), Some("agree"));
        assert_eq!(fields.all("parts").count(), 2);
        Ok(())
    }
}
