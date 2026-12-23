// SPDX-License-Identifier: MPL-2.0

//! A public name selects an entry. Only the credential issued for that
//! enrollment can use it. The host authenticates a person or a device
//! before enrolling it. These credentials stay inside one process.
use std::collections::{BTreeMap, btree_map::Entry};
use std::sync::atomic::{AtomicU64, Ordering};

/// Opaque evidence of a single enrollment. No number or name on the wire
/// can be converted into one.
///
/// ```compile_fail
/// let forged = ouro::ring::authority::Credential(1);
/// ```
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Credential(u64);

impl Credential {
    // Serials need to be unique across directories, including ones that
    // have already gone away. Publication and withdrawal are synchronized
    // by the enclosing directory, so only uniqueness needs an atomic here.
    fn issue() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let serial = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .expect("credential serials exhausted");
        Self(serial)
    }
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credential")
    }
}

/// The live enrollments of one system. The host chooses the name and
/// associated evidence. A name can be reused only after withdrawal.
pub struct Directory<Name, Evidence>(BTreeMap<Name, (Credential, Evidence)>);

impl<N, E> Default for Directory<N, E> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<N: Ord, E> Directory<N, E> {
    /// Each successful enrollment issues fresh evidence, even if another
    /// directory contains the very same name and grants.
    pub fn enroll(&mut self, name: N, evidence: E) -> Option<Credential> {
        let Entry::Vacant(place) = self.0.entry(name) else {
            return None;
        };
        let credential = Credential::issue();
        place.insert((credential, evidence));
        Some(credential)
    }

    /// Does this credential still identify this enrollment?
    pub fn authenticate(&self, name: &N, credential: Credential) -> Option<&E> {
        let (issued, evidence) = self.0.get(name)?;
        (*issued == credential).then_some(evidence)
    }

    /// Recover a live credential only after the host has matched the
    /// authenticated peer to the evidence recorded when it opened.
    pub fn resume(&self, name: &N, matches: impl FnOnce(&E) -> bool) -> Option<Credential> {
        let (credential, evidence) = self.0.get(name)?;
        matches(evidence).then_some(*credential)
    }

    /// End only the enrollment that supplied this credential. A late
    /// disconnect cannot end the next enrollment under the same name.
    pub fn withdraw(&mut self, name: &N, credential: Credential) -> bool {
        if self.authenticate(name, credential).is_none() {
            return false;
        }
        self.0.remove(name);
        true
    }

    pub(crate) fn contains_key(&self, name: &N) -> bool {
        self.0.contains_key(name)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn get_mut(&mut self, name: &N) -> Option<&mut E> {
        self.0.get_mut(name).map(|(_, evidence)| evidence)
    }
}
