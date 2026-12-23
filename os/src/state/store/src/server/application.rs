// SPDX-License-Identifier: MPL-2.0

//! An authenticated call may wait while another edit is judged. Keep the
//! evidence for this call with it until the store reserves its answer.
//! The earlier lookup explains who is asking. Only the final check can
//! establish that they still have permission to ask.
use super::{
    AGENT, Base, Caller, ON_BEHALF, Service, Signed, Store, authority, config_api, denied,
    disclosure::Evidence,
};
use crate::{Collection, Error, Result, request::Reservation};
use std::sync::Arc;
use tonic::{Request, Status};
use yaml::Value;

/// One trip through the intake. A serialized caller description cannot
/// reconstruct a delegation. Only this listener can bind its evidence
/// to the store that supplied it.
pub struct Application {
    caller: Caller,
    store: Arc<Store>,
    evidence: Evidence,
    // When two grants apply, keep both originals. The intersection in
    // the record describes the rights a subsequent delegate inherits.
    limits: Vec<Vec<String>>,
}

impl Service {
    pub(super) fn application<R>(
        &self,
        request: &Request<R>,
    ) -> std::result::Result<Application, Status> {
        // Capture first. If the lookup fails, let the ordinary ownership
        // and permission checks give their precise refusal. A later lookup
        // that happens to succeed can never repair missing evidence.
        let evidence = Evidence::capture(&self.store.state(), request);
        let mut caller = self.unheld_caller(request)?;
        if !caller.on_behalf
            && (authority::single(request, ON_BEHALF)?.is_some()
                || authority::single(request, AGENT)?.is_some())
        {
            return Err(Status::permission_denied(
                "a direct apply cannot carry a delegation",
            ));
        }
        let mut limits = Vec::new();
        if let Some(agent) = self.agent_lines(request)? {
            caller.permissions = Some(match caller.permissions {
                None => agent,
                Some(held) => {
                    let common = pki::intersect(&held, &agent);
                    limits = vec![held, agent];
                    common
                }
            });
        }
        let evidence = evidence
            .filter(|pins| pins.current(&self.store.state()))
            .ok_or_else(|| Status::permission_denied("the delegation is no longer current"))?;
        Ok(Application {
            caller,
            store: Arc::clone(&self.store),
            evidence,
            limits,
        })
    }
}

impl Application {
    /// A signed envelope uses its own authority and replay rules. A
    /// delegate must not change routes by attaching one to an action.
    pub(super) fn documents(
        &mut self,
        request: config_api::ApplyRequest,
    ) -> std::result::Result<(String, Option<Base>), Status> {
        if self.caller.on_behalf && request.envelope.is_some() {
            return Err(denied("a delegate cannot submit a signed envelope"));
        }
        self.caller.signed = request
            .signature
            .zip(request.signer)
            .map(|(signature, signer)| Signed {
                signature,
                signer,
                envelope: request.envelope,
            });
        self.caller.memory = request.memory;
        let base = request.parent.map(|parent| Base {
            namespace: request.parent_namespace,
            parent,
        });
        Ok((request.documents, base))
    }

    /// Local intake and recovery already have a trusted caller. Delegation
    /// always needs the original live records, even in the same process.
    pub fn direct(store: &Arc<Store>, caller: Caller) -> Result<Self> {
        if caller.on_behalf {
            return Err(Error::Denied(
                "acting for someone requires evidence from the listener".into(),
            ));
        }
        Ok(Self {
            store: Arc::clone(store),
            caller,
            evidence: Evidence::default(),
            limits: Vec::new(),
        })
    }

    pub fn caller(&self) -> &Caller {
        &self.caller
    }

    /// Once the queue releases us, refuse a stale call before consulting
    /// schemas or returning information about the requested operation.
    pub fn current(&self, store: &Store) -> bool {
        std::ptr::eq(store, self.store.as_ref()) && self.evidence.current(&store.state())
    }

    fn permits(&self, kind: &Collection) -> bool {
        let ty = &kind.r#type;
        self.caller
            .only
            .as_ref()
            .is_none_or(|only| only.contains(ty))
            && self.caller.permissions.as_ref().is_none_or(|granted| {
                protocol::authority::permission::delegated(granted, false, &self.limits, |lines| {
                    pki::may(lines, 'x', ty, pki::Class::Intent)
                })
            })
    }

    /// Consume the application once. Replace any identity fields supplied
    /// by the sender with the actor and effective permissions from this
    /// call. Recheck under the same lock that installs the request.
    pub fn reserve(
        self,
        kind: &Collection,
        seconds: u64,
        number: u64,
        spec: Value,
    ) -> Result<Reservation> {
        self.reserve_for(kind, seconds, number, spec, None)
    }

    /// The local intake identifies transitions and supplies the predicate
    /// on the owner's answer. A requester cannot supply it in a document.
    pub fn reserve_for(
        self,
        kind: &Collection,
        seconds: u64,
        number: u64,
        spec: Value,
        quiesces: Option<fn(&crate::Record) -> bool>,
    ) -> Result<Reservation> {
        use protocol::upgrade::lifecycle::Work;
        let Value::Map(mut fields) = spec else {
            return Err(Error::Denied("a request needs a map of fields".into()));
        };
        fields.retain(|(field, _)| field != "requester" && field != "permissions");
        fields.push((
            "requester".into(),
            Value::Scalar(self.caller.requester.clone()),
        ));
        fields.push((
            "permissions".into(),
            match &self.caller.permissions {
                None => Value::Scalar("all".into()),
                Some(lines) => Value::List(lines.iter().cloned().map(Value::Scalar).collect()),
            },
        ));
        let spec = yaml::render(&Value::Map(fields)).into_bytes();
        let key = crate::request::numbered(kind, seconds, number)?;
        let mut state = self.store.state();
        if !self.evidence.current(&state) {
            return Err(Error::Denied("the delegation is no longer current".into()));
        }
        if !self.permits(kind) {
            return Err(Error::Denied("the caller may not run this action".into()));
        }
        let work = if quiesces.is_some() {
            Work::Transition
        } else {
            Work::Change
        };
        if !state.lifecycle(std::time::Instant::now()).admits(work) {
            return Err(Error::Denied("a node transition is in progress".into()));
        }
        let (_, receipt) = state.reserve(key, spec)?;
        if let Some(quiesces) = quiesces {
            state.transition = Some(crate::request::Transition {
                receipt: receipt.clone(),
                quiesces,
            });
        }
        Ok(receipt)
    }
}

#[cfg(test)]
mod tests;
