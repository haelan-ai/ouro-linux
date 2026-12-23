// SPDX-License-Identifier: MPL-2.0

//! A signature applies to one document set. A delayed action carries
//! that authority until dispatch. During recovery, each surviving setting
//! keeps its own author even though the owners review them all together.
use super::*;
use store::server::Signed;

#[cfg(test)]
mod tests;

pub(super) enum Origin {
    Live(Application),
    Restore(Application, BTreeMap<String, Issuer>),
}

#[derive(Clone)]
pub(super) struct Issuer {
    permissions: Option<Vec<String>>,
    role: &'static str,
}

impl Issuer {
    pub(super) fn applier(caller: &Caller) -> Self {
        Self {
            permissions: caller.permissions.clone(),
            role: "applier",
        }
    }

    pub(super) fn signer(permissions: Vec<String>) -> Self {
        Self {
            permissions: Some(permissions),
            role: "signer",
        }
    }

    pub(super) fn refusal(&self, intake: &Intake, document: &Document) -> Option<String> {
        intake.grants_needs(document, self.permissions.as_deref(), self.role)
    }
}

/// Hold the identity checked for a particular header alongside the
/// rights its author can pass to an action. A courier may deliver a
/// header, but its own rights cannot become the author's.
#[derive(Clone)]
pub(super) struct Seal {
    pub(super) signed: Signed,
    pub(super) issuer: Issuer,
}

impl Seal {
    pub(super) fn check(&self, intake: &Intake, document: &Document) -> Option<String> {
        let (letter, class) = intake.letter(document);
        if self
            .issuer
            .permissions
            .as_ref()
            .is_some_and(|held| !pki::may(held, letter, &document.r#type(), class))
        {
            return Some(format!(
                "the envelope's {} lacks {letter} on {}",
                self.issuer.role,
                document.r#type()
            ));
        }
        self.issuer.refusal(intake, document)
    }

    pub(super) fn caller(&self, requester: String) -> Caller {
        Caller {
            permissions: self.issuer.permissions.clone(),
            requester,
            user: None,
            signed: None,
            memory: None,
            console: false,
            on_behalf: false,
            replays: false,
            only: None,
            member: None,
        }
    }
}
