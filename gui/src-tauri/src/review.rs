// SPDX-License-Identifier: MPL-2.0

//! A preview can outlive the command that prepared it. Keep the Rust plan
//! here while the person reads it. Only the displayed text and a one-use
//! handle cross into the window. Two previews of the very same change can
//! describe different plans, so a node and change alone cannot identify one.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use store::client::review::Handles;

// A closed window may never send its cancellation. Bound the number of
// plans and reject stale confirmations even when no other window is open.
const MAX_HELD: usize = 64;
const LIFETIME: Duration = Duration::from_secs(15 * 60);
const MISSING: &str =
    "This review is unavailable. Reviews expire after 15 minutes. Review the change again.";
const UNAVAILABLE: &str = "The app cannot access its reviews.";

/// A name may have been reassigned since the preview. Resolve it for a
/// comparison only. The reviewed plan still connects to the original peer.
pub(crate) fn verify_node(node: &str, expected: &host::endpoint::Endpoint) -> Result<(), String> {
    if &host::nodes::resolve(Some(node), None)? != expected {
        return Err(format!(
            "{node} changed since this review. Review the change again."
        ));
    }
    Ok(())
}

struct Held<K, T> {
    window: String,
    node: String,
    subject: K,
    expires: Instant,
    nonce: String,
    plan: T,
}

/// Each kind of review has a separate set of handles. The subject is
/// whatever the person chose, such as a change number or investigation.
pub(crate) struct Reviews<K, T>(Arc<Mutex<Handles<Held<K, T>>>>);

impl<K, T> Default for Reviews<K, T> {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Handles::default())))
    }
}

// A worker shares the set of reviews. No operation copies a plan.
impl<K, T> Clone for Reviews<K, T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<K: Eq, T> Reviews<K, T> {
    /// Keep each preview separately. When full, leave every open review intact.
    pub(crate) fn hold(
        &self,
        window: &str,
        node: &str,
        subject: K,
        plan: T,
    ) -> Result<String, String> {
        // The sequence number prevents reuse during this run. A fresh random
        // part also distinguishes windows, operations and app restarts where
        // another set of handles might start from the same number.
        let nonce =
            crate::nonce().map_err(|err| format!("Could not issue a review handle. {err}"))?;

        let mut held = self.0.lock().map_err(|_| UNAVAILABLE)?;
        let now = Instant::now();
        held.retain(|review| review.expires > now);
        if held.len() >= MAX_HELD {
            return Err("Close an open review before starting another.".into());
        }
        let id = held
            .insert(Held {
                window: window.to_owned(),
                node: node.to_owned(),
                subject,
                expires: now + LIFETIME,
                nonce: nonce.clone(),
                plan,
            })
            .ok_or(UNAVAILABLE)?;
        Ok(format!("{id}.{nonce}"))
    }

    /// Plans own a synchronous node client. Close that connection on a
    /// worker just as we would if the person chose to sign the plan.
    pub(crate) async fn cancel(
        &self,
        window: &str,
        node: String,
        subject: K,
        handle: String,
    ) -> Result<(), String>
    where
        K: Send + 'static,
        T: Send + 'static,
    {
        let reviews = self.clone();
        let window = window.to_owned();
        crate::read::apart(move || reviews.take(&window, &node, &subject, &handle).map(drop)).await
    }

    /// Match and consume under one lock. A cancellation and an approval
    /// racing for the same preview cannot both win. By the time the caller
    /// reaches a signer or the network even a failed attempt has spent it.
    pub(crate) fn take(
        &self,
        window: &str,
        node: &str,
        subject: &K,
        handle: &str,
    ) -> Result<T, String> {
        let (id, nonce) = handle.split_once('.').ok_or(MISSING)?;
        let id = id.parse::<u64>().map_err(|_| MISSING)?;
        let mut held = self.0.lock().map_err(|_| UNAVAILABLE)?;
        let review = held.get(id).ok_or(MISSING)?;
        if review.window != window
            || review.node != node
            || &review.subject != subject
            || review.nonce != nonce
        {
            return Err(MISSING.into());
        }
        let review = held.take(id).ok_or(MISSING)?;
        if review.expires <= Instant::now() {
            return Err(MISSING.into());
        }
        Ok(review.plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_views_of_the_same_target_keep_their_own_plan() {
        let reviews = Reviews::default();
        let first = reviews.hold("main", "north", 1, "a").unwrap();
        let second = reviews.hold("main", "north", 1, "b").unwrap();
        assert_ne!(first, second);
        assert_eq!(reviews.take("main", "north", &1, &second).unwrap(), "b");
        assert_eq!(reviews.take("main", "north", &1, &first).unwrap(), "a");
        assert!(reviews.take("main", "north", &1, &first).is_err());
    }

    #[test]
    fn a_lost_reply_cannot_trigger_a_second_delivery() {
        use store::client::review::Review;

        let reviews = Reviews::default();
        let plan = Review::new("north", 7, "open", |_, _, _| Ok::<_, ()>("Open vent")).unwrap();
        let handle = reviews.hold("main", "north", 1, plan).unwrap();
        let mut delivered = Vec::new();
        let mut confirm = || {
            let plan = reviews.take("main", "north", &1, &handle)?;
            plan.approve().submit(|node, base, document| {
                delivered.push((node, base, document));
                Err::<(), _>("reply lost".to_owned())
            })
        };

        assert_eq!(confirm().unwrap_err(), "reply lost");
        assert_eq!(confirm().unwrap_err(), MISSING);
        assert_eq!(delivered, [("north", 7, "open")]);
    }

    #[test]
    fn wrong_context_or_handle_cannot_spend_a_review() {
        let reviews = Reviews::default();
        let handle = reviews.hold("main", "north", 1, "a").unwrap();
        assert!(reviews.take("other", "north", &1, &handle).is_err());
        assert!(reviews.take("main", "south", &1, &handle).is_err());
        assert!(reviews.take("main", "north", &2, &handle).is_err());
        let changed = format!("{handle}0");
        assert!(reviews.take("main", "north", &1, &changed).is_err());
        assert_eq!(reviews.take("main", "north", &1, &handle).unwrap(), "a");
    }

    #[test]
    fn only_one_of_two_concurrent_attempts_can_use_a_review() {
        let reviews = Reviews::default();
        let handle = reviews.hold("main", "north", 1, "a").unwrap();
        let other = reviews.clone();
        std::thread::scope(|scope| {
            let first = scope.spawn(|| reviews.take("main", "north", &1, &handle));
            let second = other.take("main", "north", &1, &handle);
            assert_ne!(first.join().unwrap().is_ok(), second.is_ok());
        });
    }

    #[test]
    fn filling_the_set_never_replaces_an_active_review() {
        let reviews = Reviews::default();
        let first = reviews.hold("main", "north", 1, "first").unwrap();
        for _ in 1..MAX_HELD {
            reviews.hold("main", "north", 1, "next").unwrap();
        }
        assert!(reviews.hold("main", "north", 1, "extra").is_err());
        assert_eq!(reviews.take("main", "north", &1, &first).unwrap(), "first");
        reviews.hold("main", "north", 1, "new").unwrap();
    }

    #[test]
    fn expiry_is_checked_on_use_even_if_no_other_review_was_opened() {
        let reviews = Reviews::default();
        let id = reviews
            .0
            .lock()
            .unwrap()
            .insert(Held {
                window: "main".into(),
                node: "north".into(),
                subject: 1,
                expires: Instant::now(),
                nonce: "old".into(),
                plan: "a",
            })
            .unwrap();
        assert!(
            reviews
                .take("main", "north", &1, &format!("{id}.old"))
                .is_err()
        );
        assert!(reviews.0.lock().unwrap().is_empty());
    }
}
