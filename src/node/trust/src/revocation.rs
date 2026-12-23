// SPDX-License-Identifier: MPL-2.0

//! Revocation: certificates the organization no longer trusts, by serial,
//! as config, `trust.Revocation.v1.configuration`, so the config CA's signers say so and
//! the history keeps it. The API refuses a client whose certificate is
//! revoked, and trust refuses config a revoked signer signed. Nothing
//! needs the clock, so it holds before the node's time is set. It isn't
//! retroactive: a saved apply a signer made before its revocation was
//! applied replays before it at boot, as it did then.

use std::{error::Error, path::Path};

use config::{
    owner::Owner,
    schema::{Check, Field, Shape},
};
use controller::{Controller, Trigger};
use store::{Collection, SOCKET, client::Client};

/// The namespace trust owns.
pub const NAMESPACE: &str = "trust";
/// A revoked certificate: `name`, any name for it, and `serial`, its
/// serial number as lowercase hex, as `ouro organization revoke` writes it.
pub const REVOCATION: &str = "trust.Revocation.v1.configuration";

const SPEC: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "any name for the revoked certificate, such as whose it was",
    },
    Field {
        name: "serial",
        shape: Shape::Check(&SERIAL),
        required: true,
        description: "the certificate's serial number, as lowercase hex",
    },
    Field {
        name: "reason",
        shape: Shape::Text,
        required: false,
        description: "why it's revoked",
    },
]);

/// A serial number: lowercase hex, at most 40 digits (20 bytes, RFC 5280).
const SERIAL: Check = Check {
    format: "hex",
    check: |text| {
        (!text.is_empty() && config::schema::begins::hex(text, 40))
            .then_some(())
            .ok_or_else(|| {
                format!("{text} is not a serial number: lowercase hex, at most 40 digits")
            })
    },
    prefix: |text| config::schema::begins::hex(text, 40),
};

/// The owner of the `trust` namespace's config. A revocation is
/// permanent: the intake refuses any apply that takes one away or changes
/// it, so replaying an old signed list can't take a revocation back, and
/// one alone needs no parent. One made in error stays; reissue instead.
pub fn owner() -> Owner {
    Owner::new(&NAMESPACE_DESCRIBED, &[const { config::schema::Kind::new(REVOCATION, "a certificate the organization revoked, by its serial: trust refuses what it signs or opens", &SPEC) }]).permanent(&[REVOCATION])
}

/// A certificate's serial number, as revocations write it.
pub fn serial(certificate: &[u8]) -> Option<String> {
    release::serial(certificate)
}

/// Whether the store's config revokes the certificate `pem`.
pub fn revoked(store: &mut Client, pem: &str) -> Result<bool, String> {
    let Some(serial) = release::der(pem).and_then(|der| serial(&der)) else {
        return Ok(false);
    };
    let revocations = store
        .list(&Collection::new(NAMESPACE, REVOCATION))
        .map_err(|err| format!("reading revocations: {err}"))?;
    Ok(revocations.iter().any(|revocation| {
        String::from_utf8_lossy(&revocation.spec)
            .lines()
            .any(|line| line.trim() == format!("serial: {serial}"))
    }))
}

/// Judges and keeps revocations, as config owners do.
struct Revocations;

impl Controller for Revocations {
    fn name(&self) -> &str {
        "trust"
    }

    fn inputs(&self) -> Vec<Collection> {
        owner().inputs()
    }

    fn intents(&self) -> Vec<(Collection, String)> {
        owner().intents()
    }

    fn described(&self) -> Vec<(Collection, String)> {
        owner().described()
    }

    fn start(&mut self, _: Trigger) {}

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        owner().run(store, |_| Ok(()))?;
        Ok(())
    }
}

/// Runs the revocations' owner.
pub fn run() -> ! {
    controller::run(Revocations, Path::new(SOCKET))
}

/// The trust namespace, described.
pub const NAMESPACE_DESCRIBED: config::schema::Namespace = config::schema::Namespace::new(
    NAMESPACE,
    "the node's trust: its anchors, its TPM, recovery, who used the node and what it refused, and revoked certificates",
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revocation_kind_claims_with_its_schema_and_permanent_mark() {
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
            assert!(published.contains("\npermanent: yes\n"), "{published}");
            store::described::published(&published).unwrap();
        }
    }
}
