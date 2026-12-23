// SPDX-License-Identifier: MPL-2.0

//! A device being attached tells us what the machine can do. The caller's
//! authority tells us which of those operations we may perform for them.
//! Check here so a local program and a relayed request face the same test.

use super::{Attestor, Grant, Install, PERMISSIONS, Service, Upgrade, config_api, denied};
use crate::{Key, Phase, Read, Record, State, Store};
use std::{path::PathBuf, sync::Arc};
use tonic::{Request, Status};

const LOG: &str = "node.Log.v1.state";
const ATTESTATION: &str = "node.Attestation.v1.state";

/// Check the service outputs in the measured declaration against the
/// operations implemented here. An output requires no record writer.
pub fn direct_outputs(declared: &[String]) -> bool {
    let outputs = [LOG, ATTESTATION];
    declared.len() == outputs.len()
        && outputs
            .into_iter()
            .all(|name| declared.iter().any(|ty| ty == name))
}

/// The settings a caller may edit. Only the service can construct this
/// scope. A renderer receives the selected records and has no reason to
/// perform a second lookup after authority or settings might have changed.
pub struct EditScope<'a> {
    namespace: Option<&'a str>,
    records: &'a [Record],
}

impl EditScope<'_> {
    /// None requests every namespace.
    pub fn namespace(&self) -> Option<&str> {
        self.namespace
    }

    pub fn records(&self) -> &[Record] {
        self.records
    }
}

/// The service describes each operation's target and behavior explicitly.
/// Reading the output of an operation never grants permission to run it.
#[derive(Clone, Copy)]
enum Operation<'a> {
    Edit(Option<&'a str>),
    Logs,
    Attest,
    Upgrade,
}

impl Operation<'_> {
    fn authorize(self, held: Option<&Grant>, state: &State) -> Result<(), Status> {
        let Some(grant) = held else { return Ok(()) };
        if !grant.evidence.current(state) {
            return Err(expired());
        }
        let (letter, target, class) = match self {
            Self::Edit(namespace) => {
                if grant.allows(false, |lines| pki::may_read_config(lines, namespace)) {
                    return Ok(());
                }
                let scope = namespace
                    .map_or_else(|| "all config".to_owned(), |ns| format!("{ns}'s config"));
                return Err(Status::permission_denied(format!(
                    "this grant doesn't permit reading {scope}"
                )));
            }
            Self::Logs => ('r', LOG, pki::Class::State),
            Self::Attest => ('r', ATTESTATION, pki::Class::State),
            Self::Upgrade => ('x', "boot.Upgrade.v1.action", pki::Class::Intent),
        };
        if grant.allows(false, |lines| pki::may(lines, letter, target, class)) {
            Ok(())
        } else {
            let kind = crate::names::qualified_kind(target);
            Err(Status::permission_denied(format!(
                "this call needs {letter}:{kind}"
            )))
        }
    }
}

fn expired() -> Status {
    Status::permission_denied("the authority for this operation is no longer current")
}

/// Operations that span a wait retain the original evidence. A replacement
/// at the same address must never authorize the remainder of an old call.
enum Evidence {
    Grant(Grant),
    Upgrade(Option<Grant>),
    Install {
        endpoint: Arc<crate::writer::Endpoint>,
        api: u32,
        restorer: u32,
        generation: u64,
        saved: u64,
    },
    Local,
}

fn installer() -> Key {
    Key::new("api", "api.Install.v1.state", "default")
}

/// The API opens its temporary listener only when there is no installed
/// identity and config reports why it could not load saved settings.
/// Bind to that listener's claim, since it updates progress during upload.
fn installing(
    state: &State,
    endpoint: &Arc<crate::writer::Endpoint>,
    api: u32,
    restorer: u32,
) -> Option<(u64, u64)> {
    let marker = installer();
    let collection = marker.collection();
    let status = state.records.get(&marker)?;
    let saved = state
        .records
        .get(&Key::new("config", "config.Saved.v1.state", "default"))?;
    if status.phase != Phase::Active
        || saved.phase != Phase::Active
        || !state.claimed_by(endpoint, api, &collection)
        || !state.claimed_by(endpoint, restorer, &saved.key.collection())
        || Read::of(&saved.spec).get("why").is_none()
    {
        return None;
    }
    Some((state.claims.generation(&collection)?, saved.version))
}

impl Evidence {
    fn current(&self, state: &State) -> bool {
        match self {
            Self::Local => true,
            Self::Grant(grant) => grant.evidence.current(state),
            Self::Upgrade(held) => {
                !state.records.contains_key(&installer())
                    && held
                        .as_ref()
                        .is_none_or(|grant| grant.evidence.current(state))
            }
            Self::Install {
                endpoint,
                api,
                restorer,
                generation,
                saved,
            } => installing(state, endpoint, *api, *restorer) == Some((*generation, *saved)),
        }
    }
}

/// Only this module can pair a handler with a successful decision. Check
/// again after each wait without holding the store lock during device I/O.
pub(super) struct Permit<T> {
    store: Arc<Store>,
    evidence: Evidence,
    handler: T,
}

impl<T> Permit<T> {
    pub(super) fn get(&self) -> Result<&T, Status> {
        if self.evidence.current(&self.store.state()) {
            Ok(&self.handler)
        } else {
            Err(expired())
        }
    }
}

impl Service {
    fn operation_grant<T>(&self, request: &Request<T>) -> Result<Option<Grant>, Status> {
        let Some(who) = self.peer(request)? else {
            // The in-memory test transport has no Unix identity.
            return Ok(None);
        };
        if Some(who) == self.node.api {
            if !request.metadata().contains_key(PERMISSIONS) {
                return Err(Status::permission_denied(
                    "the API must identify the caller's grant",
                ));
            }
        } else if [
            PERMISSIONS,
            super::MEMBER_READS,
            super::PROGRAM_READS,
            super::MEMBER,
        ]
        .iter()
        .any(|name| request.metadata().contains_key(*name))
        {
            return Err(Status::permission_denied(
                "only the API may forward a grant",
            ));
        }
        Ok(self.readers_for(request, who))
    }

    pub(super) fn edit_document(
        &self,
        request: &Request<config_api::ReadRequest>,
    ) -> Result<String, Status> {
        let held = self.operation_grant(request)?;
        let namespace = request.get_ref().namespace.as_deref();
        let (records, masks) = {
            let mut state = self.store.state();
            Operation::Edit(namespace).authorize(held.as_ref(), &state)?;
            state.configuration_snapshot(self.store.configuration(), namespace)
        };
        let intake = self
            .node
            .intake
            .as_ref()
            .ok_or_else(|| denied("this store takes no config"))?;
        Ok(masks.mask_all(&intake.config(EditScope {
            namespace,
            records: &records,
        })))
    }

    fn permit<T, R>(
        &self,
        request: &Request<R>,
        operation: Operation<'_>,
        handler: Option<&T>,
        absent: &str,
    ) -> Result<Permit<T>, Status>
    where
        T: Clone,
    {
        let held = self.operation_grant(request)?;
        let state = self.store.state();
        operation.authorize(held.as_ref(), &state)?;
        let evidence = match operation {
            Operation::Upgrade => Evidence::Upgrade(held),
            _ => held.map_or(Evidence::Local, Evidence::Grant),
        };
        if !evidence.current(&state) {
            return Err(Status::permission_denied("cannot upgrade in install mode"));
        }
        Ok(Permit {
            store: self.store.clone(),
            evidence,
            handler: handler.cloned().ok_or_else(|| denied(absent))?,
        })
    }

    pub(super) fn attestor_for<R>(
        &self,
        request: &Request<R>,
    ) -> Result<Permit<Arc<dyn Attestor>>, Status> {
        self.permit(
            request,
            Operation::Attest,
            self.node.attestor.as_ref(),
            "this node has no TPM to attest with",
        )
    }

    pub(super) fn logs_for<R>(&self, request: &Request<R>) -> Result<Permit<PathBuf>, Status> {
        self.permit(
            request,
            Operation::Logs,
            self.node.logs.as_ref(),
            "this store keeps no logs",
        )
    }

    pub(super) fn upgrade_for<R>(
        &self,
        request: &Request<R>,
    ) -> Result<Permit<Arc<dyn Upgrade>>, Status> {
        self.permit(
            request,
            Operation::Upgrade,
            self.node.upgrade.as_ref(),
            "this store can't upgrade its node",
        )
    }

    pub(super) fn install_for<R>(
        &self,
        request: &Request<R>,
    ) -> Result<Permit<Arc<dyn Install>>, Status> {
        let evidence = if !self.production()
            && self.node.permissions.is_none()
            && self.node.api.is_none()
        {
            // A host can attach an inert installer to its own private socket.
            Evidence::Local
        } else {
            let api = self
                .peer(request)?
                .filter(|user| Some(*user) == self.node.api)
                .ok_or_else(|| {
                    Status::permission_denied("only the installer may install this node")
                })?;
            let restorer = self.node.restorer.ok_or_else(|| {
                Status::permission_denied("no program can confirm the saved configuration")
            })?;
            let (generation, saved) = installing(&self.store.state(), &self.writers, api, restorer)
                .ok_or_else(|| Status::permission_denied("this node isn't in install mode"))?;
            Evidence::Install {
                endpoint: self.writers.clone(),
                api,
                restorer,
                generation,
                saved,
            }
        };
        Ok(Permit {
            store: self.store.clone(),
            evidence,
            handler: self
                .node
                .install
                .clone()
                .ok_or_else(|| denied("this node isn't in install mode"))?,
        })
    }
}

#[cfg(test)]
mod tests;
