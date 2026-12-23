// SPDX-License-Identifier: MPL-2.0

//! A transient publication failure can be retried. An oversized record
//! would block every later change forever. Check the complete encoded
//! evidence before asking an owner to act or committing an envelope.
use super::*;

/// A submission records the body its audience may keep. The intake
/// supplies the body of a delayed wave when its turn arrives.
pub(super) enum Delivery<'a> {
    Submitted(Preview<'a>),
    Wave(&'a Caller),
}

/// These fields describe an admission. They grant no authority to act.
#[derive(Clone, Copy)]
pub(super) struct Preview<'a> {
    pub(super) caller: &'a Caller,
    pub(super) signer: Option<&'a str>,
    pub(super) body: &'a str,
    pub(super) base: Option<&'a Base>,
}

// The caller may lack permission to inspect the rest of the configuration.
// Give no sizes, values, record names or information about other owners.
const TOO_LARGE: &str = "The change would exceed the size limit for its history record.";

impl Preview<'_> {
    fn check(
        self,
        config: &[Document],
        verdicts: &[Verdict],
        intent: Option<String>,
    ) -> Result<(), &'static str> {
        // Publication timestamps the decision after the owners respond.
        // Reserve all decimal digits even if the clock advances or resets.
        let evidence = self.encode(verdicts, intent, u64::MAX, config);
        if evidence.to_bytes().len() > store::PAGE {
            return Err(TOO_LARGE);
        }
        Ok(())
    }

    pub(super) fn unchanged(self, store: &Store) -> Result<(), &'static str> {
        self.check(&from_settings(&store.retained_settings()), &[], None)
    }

    pub(super) fn request(
        self,
        store: &Store,
        kind: &str,
        seconds: u64,
        number: u64,
    ) -> Result<(), &'static str> {
        // The store formats the ID from the same time and sequence.
        // All its characters are plain in YAML and its length is fixed
        // before the store creates the unique occurrence.
        let id = "0".repeat(Reservation::id_len(seconds, number));
        let address = format!("{kind}/{id}");
        let verdict = Verdict {
            document: address.clone(),
            rejection: None,
        };
        self.check(
            &from_settings(&store.retained_settings()),
            &[verdict],
            Some(address),
        )
    }

    pub(super) fn settings(
        self,
        review: &store::ConfigurationReview<'_>,
        replacement: &[Document],
    ) -> Result<(), &'static str> {
        // The intake gate excludes other applies and restores through
        // publication. The owner judges the whole replacement, including
        // retained values behind masks. Unaffected namespaces still take
        // space in the resulting snapshot. A clear has just one vote.
        let mut config = from_settings(&review.retained_settings());
        config.extend_from_slice(replacement);
        config.sort_by_key(Document::id);
        let accepted = |document| Verdict {
            document,
            rejection: None,
        };
        let verdicts: Vec<_> = if replacement.is_empty() {
            review
                .proposals()
                .iter()
                .map(|key| accepted(key.namespace.clone()))
                .collect()
        } else {
            replacement.iter().map(Document::id).map(accepted).collect()
        };
        self.check(&config, &verdicts, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caller() -> Caller {
        Caller {
            requester: "gardener".into(),
            permissions: None,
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

    fn claim(store: &Store) -> (Writer, Key) {
        let owner = store.writer();
        let key = Key::new("garden", "garden.Light.v1.configuration", "west");
        store
            .claim_described(
                owner,
                &[Collection::new(
                    "garden",
                    &store.configuration().address("garden", Role::Verdict),
                )],
                "description: the owner's decision\n",
            )
            .unwrap();
        store
            .claim_intent(owner, &[key.collection()], None, "description: a light\n")
            .unwrap();
        (owner, key)
    }

    #[test]
    fn a_small_enough_document_can_still_overflow_its_history() {
        let store = Arc::new(Store::new());
        let mut intake = prepared(Arc::clone(&store), Duration::ZERO).unwrap();
        intake.signing = false;
        let (_, key) = claim(&store);
        // Both the original edit and the installed document appear in
        // the same history record. Neither alone reaches the page limit.
        let text = format!(
            "api:\n  namespace: garden\n  kind: Light\n  version: v1\n  facet: configuration\nspec:\n  name: west\n  label: {}\n",
            "a".repeat(store::PAGE / 2),
        );
        assert!(text.len() < store::PAGE);
        let (taken, rows) = intake.apply(&text, None, &caller());
        assert!(!taken);
        assert_eq!(refusal(&rows), TOO_LARGE);
        assert!(store.get(&key).is_none());
        let proposal = store.configuration().address("garden", Role::Proposal);
        assert!(!store.is_claimed(&Collection::new("garden", &proposal)));
        // The refusal consumed a sequence number and left no entry to retry.
        assert_eq!(intake.applies.lock().unwrap().begin().unwrap().number(), 2);
    }

    #[test]
    fn count_both_copies_of_the_receipt_and_reserve_room_for_reconnecting_owners() {
        let store = Arc::new(Store::new());
        let intake = prepared(Arc::clone(&store), Duration::ZERO).unwrap();
        let caller = caller();
        let preview = |body| Preview {
            caller: &caller,
            body,
            signer: None,
            base: None,
        };
        let kind = "garden.Inspect.v1.check";
        let address = format!("{kind}/9.9.{:032x}", u128::MAX);
        let verdict = Verdict {
            document: address.clone(),
            rejection: None,
        };
        let bytes = preview("a")
            .encode(&[verdict], Some(address), u64::MAX, &[])
            .to_bytes()
            .len();
        let body = "a".repeat(store::PAGE + 1 - bytes);
        // The entry fits exactly. One more digit in either component of
        // the assigned ID would exceed the limit.
        assert_eq!(preview(&body).request(&store, kind, 9, 9), Ok(()));
        assert_eq!(preview(&body).request(&store, kind, 9, 10), Err(TOO_LARGE));

        let (owner, key) = claim(&store);
        store
            .write_intents(
                &[key.collection()],
                &[(key.clone(), b"name: west\n".to_vec())],
            )
            .unwrap();
        store.release(owner);
        assert!(documents(&store, None).is_empty());
        assert_eq!(preview(&body).request(&store, kind, 9, 9), Err(TOO_LARGE));
        let published = intake.evidence(preview("edit"), &[], None);
        assert!(!published.text().contains("west"));
        claim(&store);
        assert_eq!(documents(&store, None).len(), 1);
        let review = store
            .review_configuration(1, store::configuration::Change::Clear("garden".into()))
            .unwrap();
        assert!(review.retained_settings().is_empty());
    }
}
