// SPDX-License-Identifier: MPL-2.0

//! A judge can read a request to open a valve. The report of how far
//! it opened belongs to its writer. Both records can be in the same
//! namespace and describe the same valve.
//!
//! An [Assignment] describes what the host gave one participant before
//! anyone connected. It determines who may ask for a collection. The
//! live [slot](super::Slot) still decides who holds it now.
//!
//! The host resolves identities and addresses from trusted declarations.
//! Only the proposed [Behavior] comes from the participant asking to write.
use crate::Behavior;

/// The participant's relation to the writer named for this collection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Writer {
    /// The declaration names this participant.
    Assigned,
    /// It names someone else, even if that writer has never connected.
    Other,
    /// No writer is named. This is a shared collection for writers in
    /// the namespace and the participant is one of them.
    Shared,
    /// No writer is named and no shared grant applies.
    Unassigned,
}

/// A collection's job in the review of configuration. Several collections
/// can have the same job even when their records look quite different.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    /// The intake asks the namespace's judge to review a change.
    Proposal,
    /// The judge answers that proposal through its reserved output.
    Verdict,
    /// Other evidence supplied by the judge, such as its rules or the
    /// last value it accepted.
    Judgment,
    /// The restorer supplies values for the judge to use.
    Restoration,
    /// The intake records completed changes across namespaces.
    Journal,
}

/// What a host has established about one participant at one destination.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Assignment {
    /// A host that assigns whole namespaces has only one question to ask.
    Namespace {
        /// Does this participant own this exact namespace?
        owner: bool,
    },
    /// A host that assigns collections separately also names the
    /// participants responsible for reviewing and restoring settings.
    Collection {
        /// The grant for this collection.
        writer: Writer,
        /// Does this participant judge changes in this namespace?
        judge: bool,
        /// Is this participant the designated restorer?
        restorer: bool,
    },
}

/// Facts about the collection from the same snapshot as the read.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Registration {
    /// The collection is currently registered for settings or requests.
    pub intent: bool,
    /// This participant currently holds the collection.
    pub claimed: bool,
}

impl Assignment {
    /// The declaration alone must cover an ordinary report. A judge can
    /// have additional rights to read or claim without being this writer.
    pub fn writes(self) -> bool {
        match self {
            Self::Namespace { owner } => owner,
            Self::Collection { writer, .. } => matches!(writer, Writer::Assigned | Writer::Shared),
        }
    }

    /// Check the host's declarations in both directions. Each judge
    /// needs its own verdict output, and that is the only review
    /// collection that may have a named writer.
    pub fn reserves(self, role: Role) -> bool {
        role == Role::Verdict
            && matches!(
                self,
                Self::Collection {
                    writer: Writer::Assigned,
                    judge: true,
                    ..
                }
            )
    }

    /// Can the participant compete for this collection? The host binds
    /// the role independently of the requested behavior. A valid document
    /// address is necessary for a judge's unassigned setting, but the same
    /// spelling can also name an ordinary report.
    pub fn may_claim(self, role: Option<Role>, behavior: Behavior, document: bool) -> bool {
        let Self::Collection {
            writer,
            judge,
            restorer,
        } = self
        else {
            return self.writes();
        };
        // A different writer's reservation takes precedence even if the
        // claimant can judge or restore the entire namespace.
        if writer == Writer::Other {
            return false;
        }
        if let Some(role) = role {
            // A participant cannot turn a review record into a setting,
            // request or secret. Only the intake can initiate and log reviews.
            return behavior == Behavior::Observation
                && match role {
                    Role::Proposal | Role::Journal => false,
                    Role::Verdict => self.reserves(role),
                    Role::Judgment => judge,
                    Role::Restoration => restorer,
                };
        }
        self.writes() || (judge && behavior == Behavior::Configuration && document)
    }

    /// Can this participant read as an owner? This answers only its own
    /// part of a delegated read. A judge sees the namespace's description
    /// and review, including requests assigned to other writers. The
    /// shared journal needs a separate grant.
    ///
    /// Consult the live registration only when the declaration and role
    /// leave the answer open. A saved schema alone cannot revive a claim.
    pub fn owns(
        self,
        role: Option<Role>,
        namespace_schema: bool,
        live: impl FnOnce() -> Registration,
    ) -> bool {
        if self.writes() {
            return true;
        }
        let Self::Collection {
            writer,
            judge: true,
            ..
        } = self
        else {
            return false;
        };
        if namespace_schema || role.is_some_and(|r| r != Role::Journal) {
            return true;
        }
        let registration = live();
        registration.intent || (writer == Writer::Unassigned && registration.claimed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Behavior::*;

    fn judge(writer: Writer) -> Assignment {
        Assignment::Collection {
            writer,
            judge: true,
            restorer: false,
        }
    }

    #[test]
    fn a_namespace_owner_and_a_shared_writer_have_different_reach() {
        let role = Some(Role::Judgment);
        for owner in [false, true] {
            let grant = Assignment::Namespace { owner };
            assert_eq!(grant.may_claim(None, Observation, false), owner);
            assert_eq!(grant.may_claim(role, Observation, false), owner);
            assert_eq!(grant.owns(None, false, Registration::default), owner);
            assert!(!grant.reserves(Role::Verdict));
        }
        let writer = Assignment::Collection {
            writer: Writer::Shared,
            judge: false,
            restorer: false,
        };
        assert!(writer.may_claim(None, Observation, false));
        assert!(!writer.may_claim(role, Observation, false));
    }

    #[test]
    fn a_document_address_alone_never_grants_a_claim() {
        let reviewer = judge(Writer::Unassigned);
        assert!(reviewer.may_claim(None, Configuration, true));
        assert!(!reviewer.may_claim(None, Configuration, false));
        for behavior in [Observation, Request, Secret] {
            assert!(!reviewer.may_claim(None, behavior, true));
        }
        for behavior in [Observation, Request, Secret, Configuration] {
            assert!(!judge(Writer::Other).may_claim(None, behavior, true));
            assert!(judge(Writer::Assigned).may_claim(None, behavior, true));
        }
    }

    #[test]
    fn only_the_judge_can_hold_the_reserved_verdict() {
        let role = Role::Verdict;
        let writer = Assignment::Collection {
            writer: Writer::Assigned,
            judge: false,
            restorer: false,
        };
        for denied in [
            writer,
            judge(Writer::Other),
            judge(Writer::Unassigned),
            judge(Writer::Shared),
        ] {
            assert!(!denied.reserves(role));
            assert!(!denied.may_claim(Some(role), Observation, false));
        }
        let reviewer = judge(Writer::Assigned);
        assert!(reviewer.reserves(role));
        assert!(reviewer.may_claim(Some(role), Observation, false));
    }

    #[test]
    fn a_role_controls_who_may_report_and_what_they_may_report() {
        let reviewer = judge(Writer::Unassigned);
        let restorer = Assignment::Collection {
            writer: Writer::Unassigned,
            judge: false,
            restorer: true,
        };
        for role in [
            Role::Proposal,
            Role::Judgment,
            Role::Restoration,
            Role::Journal,
        ] {
            assert!(!judge(Writer::Assigned).reserves(role));
            assert_eq!(
                reviewer.may_claim(Some(role), Observation, false),
                role == Role::Judgment
            );
            assert_eq!(
                restorer.may_claim(Some(role), Observation, false),
                role == Role::Restoration
            );
            assert_eq!(
                reviewer.owns(Some(role), false, Registration::default),
                role != Role::Journal
            );
            assert!(!restorer.owns(Some(role), false, Registration::default));
        }
        for role in [Role::Verdict, Role::Judgment, Role::Restoration] {
            for behavior in [Secret, Request, Configuration] {
                assert!(!judge(Writer::Assigned).may_claim(Some(role), behavior, true));
                assert!(!restorer.may_claim(Some(role), behavior, true));
            }
        }
    }

    #[test]
    fn the_judge_sees_the_request_without_owning_its_writers_reports() {
        let reviewer = judge(Writer::Other);
        let request = || Registration {
            intent: true,
            claimed: false,
        };
        let claim = || Registration {
            intent: false,
            claimed: true,
        };
        assert!(reviewer.owns(None, true, Registration::default));
        assert!(reviewer.owns(None, false, request));
        assert!(!reviewer.owns(None, false, Registration::default));
        assert!(!reviewer.owns(None, false, claim));
        let unassigned = judge(Writer::Unassigned);
        assert!(unassigned.owns(None, false, claim));
        assert!(!unassigned.owns(None, false, Registration::default));
    }
}
