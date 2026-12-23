// SPDX-License-Identifier: MPL-2.0

//! The trust process holds the TPM and reads the measurement logs.
//! State forwards each request over a fresh connection to that process.

use std::time::Duration;

use store::{TRUST_SOCKET, client::Client, server};

fn connect() -> Result<Client, String> {
    Client::connect_waiting(TRUST_SOCKET, Duration::from_secs(5))
        .map_err(|err| format!("reaching trust: {err}"))
}

/// Send the console's recovery phrase to the process that can use it.
pub(super) struct Recovery;

impl server::Recovery for Recovery {
    fn recover(&self, phrase: &str) -> Result<(), String> {
        connect()?
            .open_recovery(phrase)
            .map_err(|err| err.to_string())
    }
}

/// Request evidence bound to the caller's challenge and TLS connection.
pub(super) struct Tpm;

impl server::Attestor for Tpm {
    fn attest(&self, nonce: &[u8], exporter: &[u8]) -> Result<store::api::trust::Evidence, String> {
        connect()?
            .evidence(nonce, exporter)
            .map_err(|err| err.to_string())
    }
}
