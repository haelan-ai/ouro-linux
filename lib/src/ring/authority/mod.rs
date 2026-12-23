// SPDX-License-Identifier: MPL-2.0

//! Authority begins with evidence about a participant. An enrollment
//! establishes identity. A grant names the operations available to it.
//! Delegation checks those grants again for every participant.
//!
//! Follow [Directory::authenticate], [permits] and [Slot::acquire] in
//! that order. A valid identity can have no grants. Several participants
//! can be eligible to report, but only one can hold the slot.
//!
//! A host supplies authenticated identities and the appropriate grants.
//! Keep the directory and ownership records behind the host's intake.
pub mod assignment;
mod grant;
mod identity;
pub mod inventory;
mod ownership;
pub mod permission;

pub use grant::Right;
pub use identity::{Credential, Directory};
pub use ownership::{Claims, Slot};

/// Evaluate one operation on one target throughout a delegation chain.
/// The host fixes both before the traversal and includes every participant.
/// Its predicate must refuse an unrecognized credential. This function
/// rejects an empty chain even when the predicate would allow every call.
pub fn permits<T>(
    participants: impl IntoIterator<Item = T>,
    mut allowed: impl FnMut(T) -> bool,
) -> bool {
    let mut chain = participants.into_iter();
    let Some(first) = chain.next() else {
        return false;
    };
    allowed(first) && chain.all(allowed)
}
