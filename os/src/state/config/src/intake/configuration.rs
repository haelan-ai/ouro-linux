// SPDX-License-Identifier: MPL-2.0

//! Build the complete candidate for each affected namespace. Owners can
//! inspect their own proposals. Only one successful review installs them all.
use super::*;
use store::configuration::{Change, Setting};

#[cfg(test)]
pub(super) fn replacement(documents: &[Document]) -> Vec<(Key, Vec<u8>)> {
    documents
        .iter()
        .map(|d| {
            let key = d.key();
            (key, d.spec_text().into_bytes())
        })
        .collect()
}

impl Intake {
    /// Applies the documents in `text` as apply `number`. Returns whether
    /// they became active, and each one's verdict.
    pub(super) fn run(
        &self,
        number: u64,
        text: &str,
        preview: Option<Preview<'_>>,
    ) -> (bool, Vec<Verdict>) {
        let refuse = |why: String| {
            let verdict = Verdict {
                document: String::new(),
                rejection: Some(why),
            };
            (false, vec![verdict])
        };

        let documents = match parse(text) {
            Ok(documents) if documents.is_empty() => {
                return refuse("there are no documents".to_owned());
            }
            Ok(documents) => documents,
            Err(why) => return refuse(why),
        };
        if self.route(&documents, false) != Ok(Submission::Configuration) {
            return refuse("an intent is applied alone".into());
        }
        let mut ids = BTreeSet::new();
        if let Some(twice) = documents.iter().find(|d| !ids.insert(d.key())) {
            return refuse(format!("{} appears twice", twice.id()));
        }

        // An apply changes only the documents it holds: each namespace it
        // touches becomes its applied config with them set or deleted, and
        // that whole namespace is what its owner judges and writes.
        let touched: BTreeSet<String> = documents.iter().map(|d| d.namespace.clone()).collect();
        let sensitive = self.store.sensitive();
        let mut merged = Vec::new();
        let mut emptied = Vec::new();
        for namespace in &touched {
            let mut config: std::collections::BTreeMap<Key, Document> =
                crate::intake::documents(&self.store, Some(namespace))
                    .into_iter()
                    .map(|d| (d.key(), d))
                    .collect();
            // Deleting what isn't there changes nothing: a saved apply that
            // deleted what an older one set, since dropped from the slots,
            // replays the same at boot (`saved::supersede`).
            for document in documents.iter().filter(|d| d.namespace == *namespace) {
                let key = document.key();
                if document.delete {
                    config.remove(&key);
                    continue;
                }
                // The mask in a sensitive field keeps the value in force:
                // an edit of what a reader was shown, masked, changes
                // only what it changes.
                let mut document = document.clone();
                if let Some(names) = sensitive.of(&document.namespace, &document.r#type()) {
                    let in_force = config.get(&key).map(|d| &d.spec);
                    match keep_sensitive(&document.spec, in_force, names, "spec") {
                        Ok(kept) => document.spec = kept,
                        Err(why) => return refuse(format!("{}: {why}", document.id())),
                    }
                }
                config.insert(key, document);
            }
            if config.is_empty() {
                emptied.push(namespace.clone());
            }
            // Keep the published order of document IDs independent of the
            // order of storage keys.
            let start = merged.len();
            merged.extend(config.into_values());
            merged[start..].sort_by_cached_key(Document::id);
        }
        match (emptied.as_slice(), touched.len()) {
            ([], _) => {}
            ([namespace], 1) => return self.empty(number, namespace, preview),
            (namespaces, _) => {
                return refuse(format!(
                    "this apply would empty {}: emptying a namespace is applied alone",
                    namespaces.join(", ")
                ));
            }
        }
        let documents = merged;

        // Route: every document needs a plugin that owns its namespace, and
        // its type must be one that plugin writes.
        let unrouted: Vec<Verdict> = documents
            .iter()
            .filter_map(|d| {
                let owner = Collection::new(
                    &d.namespace,
                    &self
                        .store
                        .configuration()
                        .address(&d.namespace, Role::Verdict),
                );
                let r#type = Collection::new(&d.namespace, &d.r#type());
                let rejection = if self.store.secret(&r#type) {
                    format!(
                        "{} is a secret: the node hands it out, and fetch takes it",
                        d.r#type()
                    )
                } else if self.store.is_claimed(&r#type) && self.store.intent(&r#type).is_none() {
                    format!("{} is state: the node's to write, not to apply", d.r#type())
                } else if !self.store.is_claimed(&owner) {
                    format!("no plugin owns the namespace `{}`", d.namespace)
                } else if !self
                    .store
                    .claimed_with(&owner)
                    .contains(&Collection::new(&d.namespace, &d.r#type()))
                {
                    format!(
                        "{} has no kind {} version {}",
                        d.namespace, d.kind, d.version
                    )
                } else {
                    return None;
                };
                Some(Verdict {
                    document: d.id(),
                    rejection: Some(rejection),
                })
            })
            .collect();
        if !unrouted.is_empty() {
            return (false, unrouted);
        }

        // Give the store each setting once. Its owner sees the original
        // expression and the readings available to this applier. The store
        // derives both the question and the replacement from that input.
        let settings = documents
            .iter()
            .map(|document| Setting {
                r#type: document.r#type(),
                spec: document.spec.clone(),
                references: self.references(document),
            })
            .collect();
        let mut review = match self
            .store
            .review_configuration(number, Change::Settings(settings))
        {
            Ok(review) => review,
            Err(err) => return refuse(format!("reviewing config failed: {err}")),
        };
        if let Some(preview) = preview
            && let Err(why) = preview.settings(&review, &documents)
        {
            return refuse(why.to_owned());
        }
        let proposals = review.proposals().to_vec();
        for (key, document) in proposals.iter().zip(&documents) {
            let proposed = self
                .proposing(key.namespace())
                .and_then(|()| review.propose(self.writer, key));
            if let Err(err) = proposed {
                review.refuse();
                self.withdraw(&proposals);
                return refuse(format!("proposing {} failed: {err}", document.id()));
            }
        }

        // Validate: wait for every owner's verdict.
        let verdicts = self.wait(&mut review);
        let verdicts: Vec<Verdict> = documents
            .iter()
            .zip(verdicts)
            .map(|(document, verdict)| Verdict {
                document: document.id(),
                rejection: match verdict.as_deref().and_then(said) {
                    Some(said) => said
                        .err()
                        .or_else(|| crate::expression::document_references(document).err()),
                    None => Some("its owner gave no verdict in time".to_owned()),
                },
            })
            .collect();

        // A refusal ends the review. Approval still needs a final check
        // against the current owners, votes and settings under the store lock.
        if verdicts.iter().any(|v| v.rejection.is_some()) {
            review.refuse();
            self.withdraw(&proposals);
            return (false, verdicts);
        }
        let result = review.commit();
        self.withdraw(&proposals);
        match result {
            Ok(()) => (true, verdicts),
            Err(why) => refuse(format!("writing config failed: {why}")),
        }
    }

    /// Empties `namespace` as apply `number` with one proposal, [`crate::emptied`],
    /// which its owner judges against its rules and, once committed, writes
    /// by removing every document.
    pub(super) fn empty(
        &self,
        number: u64,
        namespace: &str,
        preview: Option<Preview<'_>>,
    ) -> (bool, Vec<Verdict>) {
        let verdict = |rejection: Option<String>| {
            vec![Verdict {
                document: namespace.to_owned(),
                rejection,
            }]
        };
        // A permanent kind's documents stay.
        if let Some(kept) = documents(&self.store, Some(namespace))
            .iter()
            .find(|d| self.permanent(&d.r#type()))
        {
            return (
                false,
                verdict(Some(format!(
                    "{} is permanent: emptying {namespace} would take it back",
                    kept.id()
                ))),
            );
        }
        if !self.store.is_claimed(&Collection::new(
            namespace,
            &self.store.configuration().address(namespace, Role::Verdict),
        )) {
            return (
                false,
                verdict(Some(format!("no plugin owns the namespace `{namespace}`"))),
            );
        }
        let mut review = match self
            .store
            .review_configuration(number, Change::Clear(namespace.to_owned()))
        {
            Ok(review) => review,
            Err(err) => {
                return (
                    false,
                    verdict(Some(format!("reviewing config failed: {err}"))),
                );
            }
        };
        if let Some(preview) = preview
            && let Err(why) = preview.settings(&review, &[])
        {
            return (false, verdict(Some(why.to_owned())));
        }
        let proposals = review.proposals().to_vec();
        if let Err(err) = self
            .proposing(namespace)
            .and_then(|()| review.propose(self.writer, &proposals[0]))
        {
            review.refuse();
            return (false, verdict(Some(format!("proposing failed: {err}"))));
        }
        let judged = self.wait(&mut review).pop().flatten();
        let rejection = match judged.as_deref().and_then(said) {
            Some(said) => said.err(),
            None => Some("its owner gave no verdict in time".to_owned()),
        };
        if rejection.is_some() {
            review.refuse();
            self.withdraw(&proposals);
            return (false, verdict(rejection));
        }
        if let Err(err) = review.commit() {
            self.withdraw(&proposals);
            return (false, verdict(Some(format!("emptying failed: {err}"))));
        }
        self.withdraw(&proposals);
        (true, verdict(None))
    }

    /// Poll the review that published these questions. It remembers
    /// the revision of each answer for the final check under the lock.
    fn wait(&self, review: &mut store::ConfigurationReview<'_>) -> Vec<Option<String>> {
        let deadline = Instant::now() + self.timeout;
        loop {
            let found = review.verdicts();
            if found.iter().all(Option::is_some) || Instant::now() >= deadline {
                return found;
            }
            thread::sleep(POLL);
        }
    }

    /// Claims proposals in `namespace`, the first time it has one.
    fn proposing(&self, namespace: &str) -> Result<(), store::Error> {
        let proposals = Collection::new(
            namespace,
            &self
                .store
                .configuration()
                .address(namespace, Role::Proposal),
        );
        if self.store.is_claimed(&proposals) {
            return Ok(());
        }
        self.store.claim_unmarked_described(
            self.writer,
            std::slice::from_ref(&proposals),
            &crate::PROPOSAL.published(&[], &[]),
        )
    }

    /// What `document`'s expressions read that has a value now, for its
    /// owner, after it in its proposal ([`crate::proposal`]). Its applier
    /// may read each, as the intake checked.
    fn references(&self, document: &Document) -> Vec<crate::Reference> {
        let Ok(references) = crate::expression::document_references(document) else {
            return Vec::new();
        };
        references
            .iter()
            .filter_map(|reference| {
                let key = Key::new(reference.namespace(), &reference.r#type, &reference.id);
                let record = self.store.observation(&key)?;
                let value = crate::expression::field(&record.spec, &reference.field)?;
                Some(crate::Reference {
                    r#type: reference.r#type.clone(),
                    id: reference.id.clone(),
                    field: reference.field.clone(),
                    value,
                })
            })
            .collect()
    }

    /// Removes an apply's proposals, now that it is decided.
    fn withdraw(&self, proposals: &[Key]) {
        for key in proposals {
            if let Some(record) = self.store.get(key) {
                let _ = self.store.delete(self.writer, key, record.version);
            }
        }
    }
}
