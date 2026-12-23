// SPDX-License-Identifier: MPL-2.0

//! The history and saving programs follow apply numbers in order. If
//! number 9 becomes visible before 8, they may never read 8. Reserve
//! one position before admission and keep the exact record there until
//! the store accepts it. Only the publication is retried.
#[cfg(test)]
mod cases;

use super::*;
use protocol::publication::{Blocked, Publications, Turn};

#[cfg(test)]
mod tests;

pub(super) type Due = (Document, Application, Option<u64>);
pub(super) type Stream = Publications<store::Written, Option<Due>>;
/// Evidence and any work held until it is published belong to the
/// same acceptance. A refusal has no place to put deferred authority.
pub(super) struct Applied {
    pub(super) verdicts: Vec<Verdict>,
    pub(super) evidence: store::Written,
    pub(super) due: Option<Due>,
}

type Position<'a> = Turn<'a, store::Written, Option<Due>>;

pub(super) const WAITING: &str =
    "An earlier change is awaiting publication. This change was not applied.";

pub(super) fn blocked(reason: Blocked) -> &'static str {
    match reason {
        Blocked::Pending => WAITING,
        Blocked::Exhausted => "The application sequence is exhausted.",
    }
}

impl Intake {
    pub(super) fn begin<'a>(&self, stream: &'a mut Stream) -> Result<Position<'a>, &'static str> {
        if !self.deliver(stream) {
            return Err(WAITING);
        }
        stream.begin().map_err(blocked)
    }

    /// Every entry passes through ordinary store admission. The store
    /// acknowledges a local create synchronously. A collision cannot
    /// substitute another record, even one at the expected address.
    pub(super) fn deliver(&self, stream: &mut Stream) -> bool {
        let applied = self.store.configuration().name(Role::Applied);
        let delivery = stream.publish(|number, evidence| {
            let key = Key::new(NAMESPACE, applied, &number.to_string());
            self.store
                .create(self.writer, key, evidence.clone())
                .map(|_| ())
        });
        let (number, due) = match delivery {
            Ok(None) => return true,
            Ok(Some(published)) => published,
            Err(_) => return false,
        };

        // A pending entry cannot evict the last entry callers can read.
        for old in self.store.list(&Collection::new(NAMESPACE, applied)) {
            if old
                .key
                .id
                .parse::<u64>()
                .is_ok_and(|n| number.saturating_sub(n) >= KEPT)
            {
                let _ = self.store.delete(self.writer, &old.key, old.version);
            }
        }
        if let Some(due) = due {
            self.run_due(number, due);
        }
        true
    }

    /// Capture signer, cause, parent, time and the resulting configuration
    /// once, while the gate still excludes another apply. For an envelope
    /// outside its audience, the preview contains no private body.
    pub(super) fn evidence(
        &self,
        preview: Preview<'_>,
        verdicts: &[Verdict],
        intent: Option<String>,
    ) -> store::Written {
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        preview.encode(verdicts, intent, time, &documents(&self.store, None))
    }
}

impl Preview<'_> {
    /// Size checks and publication share every field and encoding rule.
    pub(super) fn encode(
        self,
        verdicts: &[Verdict],
        intent: Option<String>,
        time: u64,
        config: &[Document],
    ) -> store::Written {
        let Self {
            caller,
            signer,
            body,
            base,
        } = self;
        let mut lines = vec![
            (
                crate::field!(APPLIED_RECORD, "requester"),
                caller.requester.clone(),
            ),
            (crate::field!(APPLIED_RECORD, "time"), time.to_string()),
        ];
        if let Some(intent) = intent {
            lines.push((crate::field!(APPLIED_RECORD, "intent"), intent.to_string()));
        }
        if let Some(signer) = signer {
            lines.push((crate::field!(APPLIED_RECORD, "signer"), signer.to_string()));
        }
        if let Some(memory) = &caller.memory {
            lines.push((
                crate::field!(APPLIED_RECORD, "based-on"),
                memory.to_string(),
            ));
        }
        if let Some(namespace) = base.and_then(|base| base.namespace.as_deref()) {
            lines.push((
                crate::field!(APPLIED_RECORD, "namespace"),
                namespace.to_owned(),
            ));
        }
        if let Some(base) = base {
            lines.push((
                crate::field!(APPLIED_RECORD, "parent"),
                base.parent.to_string(),
            ));
        }
        if let Some(signed) = &caller.signed {
            let hex: String = signed
                .signature
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            lines.push((crate::field!(APPLIED_RECORD, "signature"), hex));
        }
        for verdict in verdicts {
            let said = verdict.rejection.as_deref().unwrap_or("accepted");
            lines.push((
                crate::field!(APPLIED_RECORD, "verdict"),
                format!("{}: {said}", verdict.document),
            ));
        }
        // An apply's cause is its applier, the requester: its texts follow
        // its fields, with no source.
        let mut texts = Vec::new();
        if let Some(signed) = &caller.signed {
            texts.push((
                "certificate".to_owned(),
                format!("{}\n", signed.signer.trim_end()),
            ));
        }
        if let Some(header) = caller.signed.as_ref().and_then(|s| s.envelope.as_deref()) {
            texts.push(("envelope".to_owned(), header.to_owned()));
        }
        texts.push(("applied".to_owned(), format!("{body}\n")));
        texts.push((
            "config".to_owned(),
            config
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("---\n"),
        ));
        APPLIED_RECORD.write_sections(&lines, None, texts)
    }
}
