// SPDX-License-Identifier: MPL-2.0

//! Submit a request once and follow the answer across connections.
//!
//! An owner can acknowledge a request while it is still working. By the
//! time we ask again, another request might occupy the very same address.
//! A [Tracking] value keeps the receipt from admission together with the
//! endpoint that issued it. Reading the answer needs no copy of the
//! signing key and never sends the request a second time.

use crate::endpoint::Endpoint;
use platform::pki::Credentials;
use std::{fmt, io, time::Duration};
use store::{
    Collection, Key, Record, Verdict,
    client::{self, Decision, Observation, Receipt},
};

/// A refusal is a decision. A lost reply leaves the decision unknown.
/// Preserve that distinction even when the presentation is just one line.
#[derive(Debug)]
pub enum Failure {
    Delivery(client::Failure<client::Error>),
    Refused(Vec<Verdict>),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Delivery(error) => error.fmt(f),
            Self::Refused(verdicts) => {
                f.write_str("the node refused the request")?;
                for verdict in verdicts {
                    if let Some(reason) = &verdict.rejection {
                        write!(f, " ({reason})")?;
                    }
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for Failure {}

fn not_sent(error: impl Into<client::Error>) -> Failure {
    Failure::Delivery(client::Failure::NotSent(error.into()))
}

/// Resolve the declaration on the same connection that will carry the
/// signed request. Its result may have a different kind or version. Only
/// the node can supply the admission evidence needed to follow that result.
pub fn submit(
    endpoint: &Endpoint,
    document: &str,
    signer: &Credentials,
    timeout: Duration,
) -> Result<Tracking, Failure> {
    let documents = config::parse(document).map_err(|why| not_sent(io::Error::other(why)))?;
    let [request] = documents.as_slice() else {
        return Err(not_sent(io::Error::other("expected one request")));
    };
    if request.delete {
        return Err(not_sent(io::Error::other(
            "a deletion cannot start a request",
        )));
    }
    let collection = Collection::new(&request.namespace, &request.r#type());
    let mut node = endpoint.connect_once(Some(timeout)).map_err(not_sent)?;
    let binding = node.request_binding(&collection).map_err(not_sent)?;
    node.sign_as(signer).map_err(not_sent)?;

    // From here on only the transport knows whether a failure came before
    // or after dispatch. An accepted request survives a delay publishing
    // its history, so keep the receipt in both positive cases.
    let (accepted, awaiting_publication) = match node
        .submit_request(document, &binding, None)
        .map_err(Failure::Delivery)?
    {
        Decision::Accepted(accepted) => (accepted, false),
        Decision::AwaitingPublication(accepted) => (accepted, true),
        Decision::Refused(verdicts) => return Err(Failure::Refused(verdicts)),
    };
    Ok(Tracking {
        endpoint: endpoint.clone(),
        receipt: accepted.receipt,
        awaiting_publication,
    })
}

/// Evidence of one accepted request. The keys are useful for display.
/// They cannot replace the original receipt or redirect it to another node.
///
/// ```compile_fail,E0451
/// use host::{endpoint::Endpoint, requests::Tracking};
/// use store::client::Receipt;
/// fn redirect(endpoint: Endpoint, receipt: Receipt) -> Tracking {
///     Tracking { endpoint, receipt, awaiting_publication: false }
/// }
/// ```
#[derive(Clone, Debug)]
#[must_use]
pub struct Tracking {
    endpoint: Endpoint,
    receipt: Receipt,
    awaiting_publication: bool,
}

impl Tracking {
    /// The original destination, including the authenticated peer for TLS.
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub fn request(&self) -> &Key {
        self.receipt.request()
    }

    pub fn result(&self) -> &Key {
        self.receipt.result()
    }

    /// Whether history publication was still pending at admission.
    pub fn awaiting_publication(&self) -> bool {
        self.awaiting_publication
    }

    /// Read just the owner's report. Someone allowed to read the answer
    /// may have no access to the question. None means there is no report
    /// we can show. It tells us nothing about the request's progress.
    pub fn report(&self, timeout: Duration) -> Result<Option<Record>, String> {
        self.endpoint
            .connect_once(Some(timeout))
            .map_err(|error| error.to_string())?
            .read_report(&self.receipt)
            .map(|report| report.map(|(_, record)| record))
            .map_err(|error| error.to_string())
    }

    /// Request the joint observation only when the caller needs to know
    /// the stage of the request. The node checks access to both records.
    /// A missing observation cannot establish completion.
    pub fn outcome(&self, timeout: Duration) -> Result<Option<Observation>, String> {
        self.endpoint
            .connect_once(Some(timeout))
            .map_err(|error| error.to_string())?
            .outcome(&self.receipt)
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::schema::Described;
    use harness::{node::start_plugins, world::World};
    use std::{path::Path, thread};
    use store::client::Client;

    const WAIT: Duration = Duration::from_secs(5);
    const CHECK: &str =
        "api:\n  namespace: garden\n  kind: Inspect\n  version: v1\n  facet: check\n";
    const REPORT: &str = "garden.Finding.v7.result";
    const FINDING: Described = Described::new(REPORT, "the gardener's answer", &[]);

    fn signer() -> Credentials {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let certificate = rcgen::CertificateParams::new(Vec::new())
            .unwrap()
            .self_signed(&key)
            .unwrap()
            .pem();
        Credentials {
            ca: certificate.clone(),
            certificate,
            key: key.serialize_pem(),
        }
    }

    // The owner deliberately chooses a different name and version for the
    // answer. Keep its connection open so the same writer can finish later.
    fn gardener(socket: &Path, answer: &'static str) -> thread::JoinHandle<(Client, Record)> {
        let input = Collection::new("garden", "garden.Inspect.v1.check");
        let output = Collection::new("garden", REPORT);
        let mut owner = Client::connect(socket).unwrap();
        owner
            .claim_described(&[output], "description: the gardener's answer\n")
            .unwrap();
        owner
            .claim_request(
                &input,
                Duration::from_secs(3600),
                "description: inspect the garden\n",
                REPORT,
            )
            .unwrap();
        let mut watch = Client::connect(socket).unwrap().watch(&input).unwrap();
        assert!(matches!(
            watch.next_event().unwrap(),
            store::Event::Snapshot(_)
        ));
        thread::spawn(move || {
            let store::Event::Created(request) = watch.next_event().unwrap() else {
                panic!("expected an inspection request")
            };
            let key = Key::new("garden", REPORT, &request.key.id);
            let record = owner
                .create(key, FINDING.write_text(answer.to_owned()).unwrap())
                .unwrap();
            (owner, record)
        })
    }

    #[test]
    fn each_read_follows_the_original_admission_even_after_the_socket_is_reused() {
        let (mut node, _) = start_plugins("finding", vec![], &World::default(), WAIT);
        let endpoint = Endpoint::Socket(node.socket.clone());
        let worker = gardener(&node.socket, "phase: running\n");
        let tracking = submit(&endpoint, CHECK, &signer(), WAIT).unwrap();
        let (mut owner, first) = worker.join().unwrap();
        assert_eq!(tracking.endpoint(), &endpoint);
        assert_eq!(tracking.request().r#type, "garden.Inspect.v1.check");
        assert_eq!(tracking.result(), &first.key);
        assert_eq!(tracking.report(WAIT).unwrap().unwrap().key, first.key);
        assert_eq!(
            tracking.outcome(WAIT).unwrap().unwrap().stage.label(),
            "running"
        );

        // Acceptance was real even though the inspection later failed.
        let failed = owner
            .update(
                &first.key,
                first.version,
                FINDING
                    .write_text("phase: failed\nreason: no light\n".to_owned())
                    .unwrap(),
            )
            .unwrap();
        let observation = tracking.clone().outcome(WAIT).unwrap().unwrap();
        assert_eq!(observation.stage.label(), "failed");
        assert_eq!(observation.record.unwrap().version, failed.version);
        assert_eq!(
            tracking.report(WAIT).unwrap().unwrap().version,
            failed.version
        );
        let input = Collection::new("garden", &tracking.request().r#type);
        assert_eq!(node.client.list(&input).unwrap().len(), 1);

        // A different Engine can expose a plausible answer at the very
        // same key. Looking it up by ID would turn our failure into success.
        let mut world = World::default();
        world.set(REPORT, &first.key.id, "phase", "done");
        let (mut other, _) = start_plugins("finding", vec![], &world, WAIT);
        assert_eq!(node.socket, other.socket);
        assert!(other.client.get(&first.key).unwrap().is_some());
        assert!(tracking.report(WAIT).unwrap().is_none());
        assert!(tracking.outcome(WAIT).unwrap().is_none());
    }

    #[test]
    fn preparation_and_owner_refusals_are_distinct_and_neither_issues_a_tracker() {
        let (node, _) = start_plugins("refusal", vec![], &World::default(), WAIT);
        let endpoint = Endpoint::Socket(node.socket.clone());
        let signer = signer();
        let send = |text: &str| submit(&endpoint, text, &signer, WAIT).unwrap_err();
        // There is no request declaration yet.
        assert!(matches!(
            send(CHECK),
            Failure::Delivery(client::Failure::NotSent(_))
        ));
        let worker = gardener(&node.socket, "phase: failed\nreason: no light\n");
        for text in [
            format!("{CHECK}---\n{CHECK}"),
            format!("{CHECK}delete: true\n"),
        ] {
            assert!(matches!(
                send(&text),
                Failure::Delivery(client::Failure::NotSent(_))
            ));
        }
        let refusal = send(CHECK);
        assert!(matches!(refusal, Failure::Refused(_)), "{refusal}");
        assert!(refusal.to_string().contains("no light"), "{refusal}");
        let _owner = worker.join().unwrap();
    }
}
