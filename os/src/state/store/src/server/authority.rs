// SPDX-License-Identifier: MPL-2.0

//! A program's declaration bounds what it can claim. A successful
//! claim tells the store what it actually serves. The two checks run
//! at different times and need different evidence.

#[cfg(test)]
mod comparison;

use super::{MEMBER_READS, Node, PERMISSIONS, PROGRAM_READS, Service, store_api};
use crate::{Collection, configuration as config, names};
use protocol::{
    authority::assignment::{Assignment, Registration, Role, Writer},
    foundation::Behavior,
};
use tonic::{Request, Status};

/// The policy target shared by the condition list, watch and links.
pub(super) fn conditions(namespace: &str) -> String {
    format!("{namespace}.{}", names::CONDITIONS)
}

/// Translate the image's bindings for claims, reads and startup
/// checks. A release can change every wire name without changing a grant.
fn role(bindings: &config::Bindings, ns: &str, ty: &str) -> Option<Role> {
    use config::Role::*;
    Some(match bindings.role(ns, ty)? {
        Proposal => Role::Proposal,
        Verdict => Role::Verdict,
        Expanded => Role::Restoration,
        Accepted | Rule | RuleState => Role::Judgment,
        Applied => Role::Journal,
    })
}

impl super::disclosure::Reader<'_> {
    /// The owner of a schema is the owner of its subject. An observation
    /// gains no reader from the spelling of its facet or its lack of one.
    pub(super) fn owned(&self, who: Option<u32>, ns: &str, ty: &str) -> bool {
        let Some(who) = who else { return false };
        let base = names::described(ty);
        let assignment = self.node.assignment(who, ns, base);
        assignment.owns(
            role(&self.configuration, ns, base),
            base == ns && base != ty,
            || {
                let collection = Collection::new(ns, base);
                Registration {
                    intent: self.state.intents.contains_key(&collection),
                    claimed: self.claimed.map_or_else(
                        || self.state.claimed_by(self.writers, who, &collection),
                        |claims| claims.contains(&collection),
                    ),
                }
            },
        )
    }
}

impl Node {
    /// Resolve identities against the signed image. The peer supplies
    /// neither the writer assignment nor the judge and restorer grants.
    fn assignment(&self, who: u32, ns: &str, ty: &str) -> Assignment {
        let Some(writers) = &self.writers else {
            // Older images declare owners by exact namespace.
            let owner = self
                .owners
                .as_ref()
                .and_then(|owners| owners.get(ns))
                .is_some_and(|users| users.contains(&who));
            return Assignment::Namespace { owner };
        };
        // The namespace and its conditions are shared by local writers
        // only when the image has no exact assignment for that target.
        let writer = match writers.get(&(ns.to_owned(), ty.to_owned())) {
            Some(&user) if user == who => Writer::Assigned,
            Some(_) => Writer::Other,
            None if (ty.is_empty() || ty == conditions(ns))
                && writers.iter().any(|((n, _), w)| n == ns && *w == who) =>
            {
                Writer::Shared
            }
            None => Writer::Unassigned,
        };
        Assignment::Collection {
            writer,
            judge: self.judges.get(ns) == Some(&who),
            restorer: self.restorer == Some(who),
        }
    }

    /// The reservation is evidence of a consistent grant. It never
    /// substitutes for one, including before any programs connect.
    pub(super) fn check_roles(&self, bindings: config::Bindings) -> Result<(), String> {
        for (ns, user) in &self.judges {
            let output = bindings.address(ns, config::Role::Verdict);
            if !names::is_namespace(ns)
                || !self.assignment(*user, ns, &output).reserves(Role::Verdict)
            {
                return Err(format!("{ns} has no matching verdict writer for its judge"));
            }
        }
        if let Some(writers) = &self.writers {
            for ((ns, ty), user) in writers {
                if let Some(role) = role(&bindings, ns, ty)
                    && !self.assignment(*user, ns, ty).reserves(role)
                {
                    return Err(format!(
                        "{} conflicts with the configuration protocol",
                        Collection::new(ns, ty)
                    ));
                }
            }
        }
        Ok(())
    }
}

impl Service {
    /// A library is always observed state. Recheck the records behind a
    /// delegated read under the admission lock. Reentering the store here
    /// would try to take that lock a second time.
    pub(super) fn definition_reader(
        &self,
        held: Option<super::Grant>,
    ) -> impl Fn(&crate::State, &str, &str) -> bool + '_ {
        move |state, ns, ty| {
            held.as_ref().is_none_or(|grant| {
                if !grant.evidence.current(state) {
                    return false;
                }
                let owns = grant
                    .who
                    .is_some_and(|who| self.node.assignment(who, ns, ty).writes());
                grant.allows(owns, |permissions| {
                    pki::may(permissions, 'r', ty, pki::Class::State)
                })
            })
        }
    }

    pub(super) fn owns(&self, who: u32, c: &Collection) -> bool {
        (self.node.writers.is_none() && self.node.owners.is_none())
            || self.node.assignment(who, c.namespace(), &c.r#type).writes()
    }

    /// A caller cannot claim another program's declared collection by
    /// describing it as a configuration document. Check before dispatch
    /// and use the same precedence as Claim for secret and intent.
    pub(super) fn may_claim(
        &self,
        who: u32,
        ns: &str,
        ty: &str,
        request: &store_api::ClaimRequest,
    ) -> bool {
        let behavior = match (request.secret, &request.intent) {
            (true, _) => Behavior::Secret,
            (false, Some(intent)) if intent.lifetime.is_some() => Behavior::Request,
            (false, Some(_)) => Behavior::Configuration,
            (false, None) => Behavior::Observation,
        };
        self.node.assignment(who, ns, ty).may_claim(
            role(&self.store.configuration(), ns, ty),
            behavior,
            config::document_name(ns, ty).is_some(),
        )
    }
}

/// A duplicate or unreadable constraint cannot be treated as absent.
/// Otherwise two stages could act on different identities for one call.
pub(super) fn single<'a, T>(
    request: &'a Request<T>,
    name: &'static str,
) -> Result<Option<&'a str>, Status> {
    let mut values = request.metadata().get_all(name).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(Status::invalid_argument(format!("duplicate {name}")));
    }
    first
        .to_str()
        .map(Some)
        .map_err(|_| Status::invalid_argument(format!("invalid {name}")))
}

/// What the current program can read, together with all restrictions
/// supplied by the participants it represents.
#[derive(Clone, Default)]
pub(super) struct Grant {
    pub(super) evidence: super::disclosure::Evidence,
    pub(super) permissions: Vec<String>,
    /// The program's user, whose own types it reads without a permission.
    pub(super) who: Option<u32>,
    /// Every restriction must allow the same operation on the same class.
    pub(super) limits: Vec<Vec<String>>,
}

impl Grant {
    pub(super) fn allows(&self, owned: bool, by: impl Fn(&[String]) -> bool) -> bool {
        protocol::authority::permission::delegated(&self.permissions, owned, &self.limits, by)
    }

    /// Decode only on a call from apid. Missing, duplicated or invalid
    /// authority never falls back to apid's own permissions.
    pub(super) fn forwarded<T>(request: &Request<T>) -> Self {
        let metadata = request.metadata();
        let lines = |name: &'static str| -> Option<Vec<String>> {
            let value = single(request, name).ok()??;
            if value.is_empty() {
                return Some(Vec::new());
            }
            value
                .split(',')
                .map(|line| pki::letters_and_reach(line).ok().map(|_| line.to_owned()))
                .collect()
        };
        let Some(permissions) = lines(PERMISSIONS) else {
            return Self::default();
        };
        if !metadata.contains_key(MEMBER_READS) && !metadata.contains_key(PROGRAM_READS) {
            return Self {
                permissions,
                ..Self::default()
            };
        }
        match (lines(MEMBER_READS), lines(PROGRAM_READS)) {
            (Some(member), Some(program)) if permissions.is_empty() => Self {
                permissions: pki::intersect(&member, &program),
                limits: vec![member, program],
                evidence: Default::default(),
                who: None,
            },
            _ => Self::default(),
        }
    }
}

impl std::ops::Deref for Grant {
    type Target = [String];
    fn deref(&self) -> &[String] {
        &self.permissions
    }
}

#[test]
fn a_replaced_grant_cannot_authorize_a_definition_at_admission() {
    use super::{GRANT, ON_BEHALF, disclosure::Evidence};
    use crate::{Key, Store};
    let ns = "garden.labels";
    let ty = "garden.labels.Definition.v1.definition";
    let service = Service {
        node: Node {
            writers: Some([((ns.into(), ty.into()), 42)].into()),
            ..Node::default()
        },
        store: Store::new().into(),
        writers: Default::default(),
    };
    let db = &service.store;
    let writer = db.writer();
    let voucher = Key::of(GRANT, "call");
    db.claim_described(writer, &[voucher.collection()], "description: A grant.\n")
        .unwrap();
    let issued = db
        .create(
            writer,
            voucher.clone(),
            b"requester: gardener\npermissions: r:garden.labels.Definition\n".to_vec(),
        )
        .unwrap();
    let mut request = Request::new(());
    request
        .metadata_mut()
        .insert(ON_BEHALF, "grant:call".parse().unwrap());
    let resolve = || {
        let evidence = Evidence::capture(&db.state(), &request).unwrap();
        let (_, limit) = super::vouched(&db.get(&voucher).unwrap().spec).unwrap();
        service.definition_reader(Some(Grant {
            evidence,
            who: Some(42),
            limits: vec![limit.unwrap()],
            ..Grant::default()
        }))
    };
    let first = resolve();
    assert!(first(&db.state(), ns, ty));

    // The program still owns the library and the next grant is broader.
    // Only a fresh request can use that replacement.
    db.update(
        writer,
        &voucher,
        issued.version,
        b"requester: visitor\npermissions: r:garden.labels\n".to_vec(),
    )
    .unwrap();
    assert!(!first(&db.state(), ns, ty));
    let next = resolve();
    assert!(next(&db.state(), ns, ty));
}

#[test]
fn no_stage_can_pick_one_of_two_constraints() {
    for name in [
        super::WRITER,
        super::ON_BEHALF,
        super::AGENT,
        PERMISSIONS,
        super::MEMBER,
        super::REQUESTER,
    ] {
        let mut request = Request::new(());
        assert_eq!(single(&request, name).unwrap(), None);
        request
            .metadata_mut()
            .append(name, "first".parse().unwrap());
        assert_eq!(single(&request, name).unwrap(), Some("first"));
        request
            .metadata_mut()
            .append(name, "other".parse().unwrap());
        assert!(single(&request, name).is_err());
    }
}

impl Service {
    // A signed grant lets a reconnecting program complete its own
    // obligation. Without a program manifest, bind to the original
    // session so another local client cannot complete it by name.
    pub(super) fn cleanup(
        &self,
        request: Request<store_api::FinalizerRequest>,
        finish: bool,
    ) -> Result<tonic::Response<store_api::Done>, Status> {
        let writer = self.writer(&request)?;
        let peer = self.peer(&request)?;
        let input = request.into_inner();
        let key = crate::api::key(input.key);
        let holder = self
            .node
            .cleanup_holder(peer, writer, &input.name, &key.r#type)?;
        super::done(self.store.cleanup(
            &key,
            &input.name,
            holder,
            Some((writer, input.version)),
            finish,
        ))
    }
}

impl Node {
    fn cleanup_holder(
        &self,
        peer: Option<u32>,
        writer: crate::Writer,
        name: &str,
        ty: &str,
    ) -> Result<crate::lifecycle::Holder, Status> {
        use crate::lifecycle::Holder;
        if self.writers.is_none()
            && self.owners.is_none()
            && self.permissions.is_none()
            && self.cleanup.is_empty()
        {
            return Ok(Holder::Session(writer));
        }
        let user = peer.ok_or_else(|| Status::permission_denied("cleanup needs a Unix peer"))?;
        if !self.cleanup.contains(&(user, name.into(), ty.into())) {
            return Err(Status::permission_denied(
                "no cleanup grant for this program and collection",
            ));
        }
        Ok(Holder::Program(user))
    }
}

#[test]
fn cleanup_grants_match_the_peer_program_and_exact_type() {
    let mut node = Node::default();
    let ty = "garden.Light.v1.state";
    node.cleanup.insert((42, "mirror".into(), ty.into()));
    let db = crate::Store::new();
    let first = node
        .cleanup_holder(Some(42), db.writer(), "mirror", ty)
        .unwrap();
    let next = node
        .cleanup_holder(Some(42), db.writer(), "mirror", ty)
        .unwrap();
    assert_eq!(first, next);
    for (uid, name, collection) in [
        (None, "mirror", ty),
        (Some(43), "mirror", ty),
        (Some(42), "other", ty),
        (Some(42), "mirror", "garden.Light.v2.state"),
    ] {
        assert!(
            node.cleanup_holder(uid, db.writer(), name, collection)
                .is_err()
        );
    }
}
