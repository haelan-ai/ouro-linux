// SPDX-License-Identifier: MPL-2.0

//! A host approves the image and the exact contributions it will start.
//! Libraries contribute definitions. The host independently supplies
//! permission to publish each added edition.
//!
//! The image is the executable. The plan says which definitions, schemas and
//! participants accompany it. An approving host measures both together, then the
//! launching host checks what it received. Only the latter holds the live engine.
mod manifest;

use super::{Engine, Identity};
use crate::{Definition, Key, Refusal, Right, Schema, VerifiedImage};
use std::collections::{BTreeMap, BTreeSet};

/// Additions to the program's standard vocabulary. Order matters. A later
/// definition may depend on an earlier definition in this release.
#[derive(Default, Clone)]
pub struct Release {
    pub(super) libraries: Vec<Vec<Definition>>,
    pub(super) schemas: Vec<Schema>,
    pub(super) participants: Vec<(String, Vec<Right>)>,
}

impl Release {
    /// Include a library in the order in which the Ring will consider it.
    pub fn library(mut self, terms: Vec<Definition>) -> Self {
        self.libraries.push(terms);
        self
    }

    /// Declare a collection after all the libraries have been admitted.
    pub fn schema(mut self, schema: Schema) -> Self {
        self.schemas.push(schema);
        self
    }

    /// Enroll a participant with these initial rights. Enrollment and
    /// eligibility alone never acquire a collection.
    pub fn participant(mut self, name: &str, rights: impl IntoIterator<Item = Right>) -> Self {
        self.participants
            .push((name.into(), rights.into_iter().collect()));
        self
    }

    /// Bind the proposal to an independently checked image and host-approved
    /// composition. The host must authenticate both the expectation and the
    /// publication grants. A matching digest alone cannot identify a signer.
    pub fn verify(
        self,
        image: VerifiedImage,
        expected: [u8; 32],
        permits: &[Key],
    ) -> Result<VerifiedRelease, Refusal> {
        // 1. Recreate the measurement over the actual inputs. Verifying just the
        // executable would leave the list of requested grants unchecked.
        if self.measure(&image) != expected {
            return Err(Refusal::ReleaseMismatch);
        }
        // 2. A matching release still needs the right to supply each edition.
        // Exact keys keep a permit for one unit from covering another edition or a
        // sibling namespace.
        let permitted: BTreeSet<_> = permits.iter().cloned().collect();
        if !self
            .libraries
            .iter()
            .flatten()
            .all(|d| permitted.contains(&d.key))
        {
            return Err(Refusal::Denied);
        }
        // 3. Move the checked inputs into a sealed value. The caller cannot edit a
        // grant or swap a library between verification and launch.
        Ok(VerifiedRelease {
            image,
            plan: self,
            digest: expected,
        })
    }
}

/// A sealed startup proposal. The Ring still checks definitions, schemas
/// and grants during startup.
///
/// ```compile_fail
/// fn unchecked(plan: ouro::Release) {
///     ouro::Engine::launch(plan);
/// }
/// ```
pub struct VerifiedRelease {
    pub(super) image: VerifiedImage,
    pub(super) plan: Release,
    pub(super) digest: [u8; 32],
}

/// Returned only after the entire release has been admitted. The trusted
/// host hands each credential to its authenticated participant.
pub struct Launch {
    /// The single running system.
    pub engine: Engine,
    /// Authority for subsequent enrollment, grants, and private audit.
    pub steward: Identity,
    /// Credentials named by the release, with only the declared rights.
    pub participants: BTreeMap<String, Identity>,
}
