// SPDX-License-Identifier: MPL-2.0

//! One application can replace several settings or ask for one action.
//! The host supplies the authenticated evidence, including a stable
//! description of the owners who are judging a proposed configuration.
//! The Engine decides whether the whole proposal can pass together.
use std::collections::BTreeMap;

/// What the caller is submitting. The admitted declaration determines
/// the operation. A spelling or an address suffix cannot choose it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// A setting or its withdrawal.
    Setting,
    /// A single bounded request.
    Request,
    /// A caller tried to delete an action like a setting.
    DeleteRequest,
}

/// The two kinds of work that come through admission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submission {
    /// A set of settings judged as a unit.
    Configuration,
    /// One action or check with a separately reported result.
    Request,
}

/// The reason a document set cannot be routed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalid {
    /// No documents were supplied.
    Empty,
    /// Requests must be submitted alone.
    Mixed,
    /// Only a configuration can be deleted this way.
    DeleteRequest,
    /// A program acting on behalf of a caller can only ask for an action.
    DelegatedConfiguration,
}

/// Decide the route before asking any owner to perform work. Explicit
/// empty-namespace edits are represented by one setting withdrawal.
pub fn classify(
    items: impl IntoIterator<Item = Item>,
    delegated: bool,
) -> Result<Submission, Invalid> {
    let mut route = None;
    for item in items {
        route = Some(match (route, item) {
            (None, Item::Request) => Submission::Request,
            (None, Item::DeleteRequest) => return Err(Invalid::DeleteRequest),
            (None | Some(Submission::Configuration), Item::Setting) => Submission::Configuration,
            _ => return Err(Invalid::Mixed),
        });
    }
    match route {
        None => Err(Invalid::Empty),
        Some(Submission::Configuration) if delegated => Err(Invalid::DelegatedConfiguration),
        Some(kind) => Ok(kind),
    }
}

/// An uncommitted set of proposals tied to one starting point. The
/// snapshot can include owner generations and versions of earlier values.
/// Capture it before publishing the questions to the owners.
#[must_use = "collect every owner's decision or drop the review"]
pub struct Review<K, S, C> {
    keys: Vec<K>,
    candidates: Vec<C>,
    positions: BTreeMap<K, usize>,
    snapshot: S,
}

/// No candidate escapes a refusal, even when the last entry fails.
#[derive(Debug, PartialEq, Eq)]
pub enum Blocked<E> {
    /// Nothing to judge.
    Empty,
    /// Two decisions would touch the same destination.
    Duplicate,
    /// Authority or the basis of the proposal changed during review.
    Changed,
    /// A required judgment failed or was missing.
    Refused(E),
}

/// All decisions have succeeded together. Consume under the same
/// exclusive access as the final check. Only the review constructs this.
#[derive(Debug, PartialEq, Eq)]
pub struct Approved<T>(Vec<T>);

impl<T> Approved<T> {
    /// Transfer all the approved work to the host in proposal order.
    pub fn into_changes(self) -> Vec<T> {
        self.0
    }
}

impl<K: Ord + Clone, S: Eq, C> Review<K, S, C> {
    /// Take each proposal address and its candidate together. Keep their
    /// order for publication, and index them for owners answering out of
    /// order. Even two identical values at one address would be ambiguous.
    pub fn open(
        entries: impl IntoIterator<Item = (K, C)>,
        snapshot: S,
    ) -> Result<Self, Blocked<()>> {
        let (keys, candidates): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
        if keys.is_empty() {
            return Err(Blocked::Empty);
        }
        let positions: BTreeMap<_, _> = keys.iter().cloned().zip(0..).collect();
        if positions.len() != keys.len() {
            return Err(Blocked::Duplicate);
        }
        Ok(Self {
            keys,
            candidates,
            positions,
            snapshot,
        })
    }

    /// Publish questions in the same order as the proposed changes.
    pub fn keys(&self) -> &[K] {
        &self.keys
    }

    /// The owner's question must come from this exact candidate.
    pub fn candidate(&self, key: &K) -> Option<&C> {
        self.positions
            .get(key)
            .map(|&index| &self.candidates[index])
    }

    /// The caller can refuse a change, but cannot supply a replacement.
    /// Hold exclusive access from the snapshot check through installation.
    /// A refusal anywhere drops the entire batch.
    ///
    /// ```compile_fail,E0308
    /// # use ouro::engine::admission::Review;
    /// let review = Review::open([(1, "orchids")], 3).unwrap();
    /// review.finish(&3, |_, _| Ok::<_, ()>("sunflowers")).unwrap();
    /// ```
    pub fn finish<E>(
        self,
        current: &S,
        decide: impl Fn(&K, &C) -> Result<(), E>,
    ) -> Result<Approved<(K, C)>, Blocked<E>> {
        self.admit_with(current, |key, candidate| {
            decide(&key, &candidate)?;
            Ok((key, candidate))
        })
    }

    // Only the Engine itself may turn a candidate into a different type
    // during admission. The local Ring builds a validated record here.
    pub(crate) fn admit_with<T, E>(
        self,
        current: &S,
        decide: impl Fn(K, C) -> Result<T, E>,
    ) -> Result<Approved<T>, Blocked<E>> {
        if &self.snapshot != current {
            return Err(Blocked::Changed);
        }
        self.keys
            .into_iter()
            .zip(self.candidates)
            .map(|(key, candidate)| decide(key, candidate).map_err(Blocked::Refused))
            .collect::<Result<Vec<_>, _>>()
            .map(Approved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_whole_original_batch_can_leave_review() {
        let open = || Review::open([(2, "orchids"), (1, "sunflowers")], 5).unwrap();
        assert_eq!(
            open().finish(&5, |_, &flower| {
                if flower == "sunflowers" {
                    Err("closed")
                } else {
                    Ok(())
                }
            }),
            Err(Blocked::Refused("closed"))
        );
        assert_eq!(
            open().finish(&6, |_, _| Ok::<_, ()>(())),
            Err(Blocked::Changed)
        );
        let plan = open();
        assert_eq!(plan.keys(), [2, 1]);
        assert_eq!(plan.candidate(&2), Some(&"orchids"));
        assert_eq!(plan.candidate(&1), Some(&"sunflowers"));
        assert!(plan.candidate(&0).is_none());
        let batch = plan.finish(&5, |_, _| Ok::<_, ()>(())).unwrap();
        assert_eq!(batch.into_changes(), [(2, "orchids"), (1, "sunflowers")]);
    }
}
