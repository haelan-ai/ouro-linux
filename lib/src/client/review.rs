// SPDX-License-Identifier: MPL-2.0

//! A person may leave two previews open. The second must never change
//! what happens when they confirm the first.
//!
//! A [Review] keeps the selected destination, the state the person saw
//! and the exact proposed change together. [Approved] consumes those
//! inputs in a single dispatch. The receiving system still has to check
//! that the person may act and that the original state still holds.
//!
//! A host supplies immutable snapshots and a faithful renderer. A type
//! can keep those inputs together. It cannot tell whether a person read
//! the text or whether the renderer explained the change accurately.
use std::collections::BTreeMap;

/// The three inputs that must survive a pause for confirmation.
struct Change<T, B, D> {
    target: T,
    base: B,
    documents: D,
}

/// A prepared change. The host may show the preview many times.
/// Dropping it cancels the review without a submission.
///
/// ```compile_fail,E0599
/// # use ouro::client::review::Review;
/// fn skip_confirmation(review: Review<(), (), (), String>) {
///     review.submit(|_, _, _| ());
/// }
/// ```
#[must_use = "show the preview and ask for approval, or drop it to cancel"]
pub struct Review<T, B, D, P> {
    change: Change<T, B, D>,
    preview: P,
}

impl<T, B, D, P> Review<T, B, D, P> {
    /// Render from borrowed inputs before returning a review. If the
    /// preview cannot be produced, there is nothing to approve.
    pub fn new<E>(
        target: T,
        base: B,
        documents: D,
        render: impl FnOnce(&T, &B, &D) -> Result<P, E>,
    ) -> Result<Self, E> {
        let preview = render(&target, &base, &documents)?;
        Ok(Self {
            change: Change {
                target,
                base,
                documents,
            },
            preview,
        })
    }

    /// Where the proposed change would take effect.
    pub fn target(&self) -> &T {
        &self.change.target
    }

    /// The presentation prepared from this change.
    pub fn preview(&self) -> &P {
        &self.preview
    }

    /// Only the review itself can pass its contents to submission.
    pub fn approve(self) -> Approved<T, B, D> {
        Approved(self.change)
    }
}

/// A decision about one change. The caller provides the transport.
/// A lost reply does not authorize another dispatch.
///
/// ```compile_fail,E0382
/// # use ouro::client::review::Approved;
/// fn repeat(decision: Approved<(), (), ()>) {
///     decision.submit(|_, _, _| ());
///     decision.submit(|_, _, _| ());
/// }
/// ```
#[must_use = "submit this decision once or drop it"]
pub struct Approved<T, B, D>(Change<T, B, D>);

impl<T, B, D> Approved<T, B, D> {
    /// Dispatch using the original inputs. The destination must compare
    /// the supplied base with its current state at admission.
    pub fn submit<R>(self, dispatch: impl FnOnce(T, B, D) -> R) -> R {
        let Change {
            target,
            base,
            documents,
        } = self.0;
        dispatch(target, base, documents)
    }
}

/// A host can hold several reviews while a user moves between windows.
/// Each handle names one entry for the lifetime of this table. A handle
/// is a lookup key. The host authenticates its caller separately, binds
/// it to the correct session and limits the number of pending reviews.
pub struct Handles<T> {
    last: u64,
    entries: BTreeMap<u64, T>,
}

impl<T> Default for Handles<T> {
    fn default() -> Self {
        Self {
            last: 0,
            entries: BTreeMap::new(),
        }
    }
}

impl<T> Handles<T> {
    /// Allocate once. Exhaustion refuses an insertion before any ID can repeat.
    pub fn insert(&mut self, item: T) -> Option<u64> {
        self.last = self.last.checked_add(1)?;
        self.entries.insert(self.last, item);
        Some(self.last)
    }

    /// Check the session and selection before taking a decision.
    pub fn get(&self, id: u64) -> Option<&T> {
        self.entries.get(&id)
    }

    /// Remove before dispatch so a retry cannot repeat the operation.
    pub fn take(&mut self, id: u64) -> Option<T> {
        self.entries.remove(&id)
    }

    /// Discard abandoned reviews without reissuing their handles.
    pub fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        self.entries.retain(|_, item| keep(item))
    }

    /// The number of outstanding previews.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether any decisions are still outstanding.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_review_survives_another_preview_of_the_same_destination() {
        let show = |position| {
            Review::new("vent", 0, position, |vent, before, after| {
                Ok::<_, ()>(format!("{vent} from {before} to {after}"))
            })
            .unwrap()
        };
        let mut handles = Handles::default();
        let first = handles.insert(show(25)).unwrap();
        let second = handles.insert(show(50)).unwrap();
        assert_eq!(handles.len(), 2);
        assert_eq!(handles.get(first).unwrap().preview(), "vent from 0 to 25");
        let choice = handles.take(first).unwrap().approve();
        assert!(handles.take(first).is_none());
        assert_eq!(choice.submit(|t, b, d| (t, b, d)), ("vent", 0, 25));
        handles.retain(|_| false);
        assert!(handles.is_empty());
        assert!(handles.take(second).is_none());
        let next = handles.insert(show(25)).unwrap();
        assert!(next > second);
        assert!(handles.take(first).is_none());
    }

    #[test]
    fn an_unrenderable_change_cannot_be_approved() {
        let plan = Review::new("vent", 0, 25, |_, _, _| Err::<(), _>("missing units"));
        assert!(matches!(plan, Err("missing units")));
    }

    #[test]
    fn a_full_counter_never_replaces_another_preview() {
        let mut handles = Handles {
            last: u64::MAX - 1,
            entries: BTreeMap::new(),
        };
        let id = handles.insert("first").unwrap();
        assert!(handles.insert("second").is_none());
        assert_eq!(handles.take(id), Some("first"));
        assert!(handles.insert("third").is_none());
    }
}
