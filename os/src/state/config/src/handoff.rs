// SPDX-License-Identifier: MPL-2.0

//! A reboot can interrupt the very work that explains it. A writer knows
//! which result it published. History knows which snapshot reached disk and
//! which checkpoint the TPM confirmed. A short-lived receipt joins the two.

mod transition;
pub(crate) use transition::live_media;
pub use transition::{
    Admissions, BOOT, NODE, Persistence, checkpoint, power, rollback, transition,
};

use crate::schema::{Described, Nature, Observed, Shape};
use protocol::history::Hash;
use store::{Key, Read};

pub const RESULT: &str = "boot.Upgrade.v1.result";

/// This mapping is local to the platform. The store binds each predicate
/// to one reservation, including its engine and writer generation.
pub(crate) fn quiesces(kind: &store::Collection) -> Option<fn(&store::Record) -> bool> {
    match (kind.namespace(), kind.r#type.as_str()) {
        ("node", "node.Reboot.v1.action" | "node.Shutdown.v1.action") => Some(|_| true),
        ("boot", "boot.SecureBoot.v1.action") => Some(|row| {
            matches!(
                Read::of(&row.spec).get("phase"),
                Some("staged" | "rebooting")
            )
        }),
        ("boot", "boot.Upgrade.v1.action") => {
            Some(|row| Read::of(&row.spec).get("step") == Some("rebooting"))
        }
        _ => None,
    }
}

/// Only history writes these. After reboot recovery establishes the chain
/// again from disk and the TPM. The receipt itself never crosses that boot.
pub const CHECKPOINT: Described = Described::new(
    "history.Checkpoint.v1.state",
    "a saved handoff covered by a checkpoint read back from the TPM",
    &[
        Observed {
            name: "result",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "digest of the saved handoff, excluding the separately disclosed cause",
        },
        Observed {
            name: "checkpoint",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the checkpoint index after the named change reached the TPM",
        },
    ],
);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Handoff {
    id: String,
    result: Hash,
    application: Option<transition::Application>,
}

impl Handoff {
    /// Only the outgoing boot may request a checkpoint. A recovered answer
    /// from a previous boot must never spend another TPM write.
    pub fn pending(key: &Key, spec: &[u8], boot: &str) -> Option<Self> {
        if key.id.is_empty() || boot.is_empty() {
            return None;
        }
        if key.namespace() != "boot" || key.r#type != RESULT {
            return transition::pending(key, spec, boot);
        }
        let fields = Read::declaration(spec)?;
        let field = |name: &str| fields.get(name)?.as_str();
        if field("boot") != Some(boot)
            || field("phase") != Some("running")
            || field("step") != Some("rebooting")
            || !matches!(field("slot"), Some("A" | "B"))
        {
            return None;
        }
        protocol::upgrade::Selection::new(
            field("release")?,
            field("measurement")?,
            field("transfer")?,
            field("slot")?,
        )?;
        // A reader may see the result without its cause. The request ID
        // binds the two independently of that visibility. Reject a visible
        // cause that points at a different request.
        if let Some(source) = fields.get("source")
            && store::links::key(source.as_str()?)? != Key::of("boot.Upgrade.v1.action", &key.id)
        {
            return None;
        }
        let yaml::Value::Map(mut values) = fields else {
            return None;
        };
        values.retain(|(name, _)| name != "source");
        let result = Hash::of(yaml::render(&yaml::Value::Map(values)).as_bytes());
        Some(Self {
            id: key.id.clone(),
            result,
            application: None,
        })
    }

    pub fn key(&self) -> Key {
        Key::of(CHECKPOINT.r#type(), &self.id)
    }

    pub fn receipt(&self, number: u64, checkpoint: Hash) -> store::Written {
        CHECKPOINT.write(
            &[
                (crate::field!(CHECKPOINT, "result"), self.result.to_string()),
                (
                    crate::field!(CHECKPOINT, "checkpoint"),
                    checkpoint.to_string(),
                ),
            ],
            &Key::of("history.Change.v1.state", &number.to_string()).to_string(),
        )
    }

    /// Follow the receipt to the specific change it names. A checkpoint
    /// for another result, even on the same slot, cannot authorize this one.
    pub fn evidence(&self, key: &Key, spec: &[u8]) -> Option<(Key, Hash)> {
        if *key != self.key() {
            return None;
        }
        let fields = Read::declaration(spec)?;
        let field = |name: &str| fields.get(name)?.as_str();
        if Hash::parse(field("result")?)? != self.result {
            return None;
        }
        let change = store::links::key(field("source")?)?;
        if change.namespace() != "history"
            || change.r#type != "history.Change.v1.state"
            || change.id.parse::<u64>().ok()? == 0
        {
            return None;
        }
        Some((change, Hash::parse(field("checkpoint")?)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = "phase: running\nstep: rebooting\nslot: B\nboot: first\nrelease: base\nmeasurement: image\ntransfer: upload\n";

    #[test]
    fn a_different_request_or_transfer_cannot_borrow_the_receipt() {
        let key = Key::of(RESULT, "r");
        let saved = Handoff::pending(&key, BODY.as_bytes(), "first").unwrap();
        let written = format!("{BODY}source: boot.Upgrade.v1.action/r\n");
        let live = Handoff::pending(&key, written.as_bytes(), "first").unwrap();
        assert_eq!(saved, live);
        let index = Hash([9; 32]);
        let receipt = saved.receipt(56, index).to_bytes();
        assert_eq!(
            live.evidence(&saved.key(), &receipt),
            Some((Key::of("history.Change.v1.state", "56"), index))
        );
        let other = Key::of(CHECKPOINT.r#type(), "other");
        assert!(live.evidence(&other, &receipt).is_none());
        for (field, replacement) in [
            ("slot: B", "slot: A"),
            ("upload", "new"),
            ("image", "another"),
            ("base", "other"),
        ] {
            let body = BODY.replace(field, replacement);
            let different = Handoff::pending(&key, body.as_bytes(), "first").unwrap();
            assert!(different.evidence(&saved.key(), &receipt).is_none());
        }
        for bad in [
            b"".as_slice(),
            b"result: bad\n",
            saved.receipt(0, index).to_bytes().as_slice(),
        ] {
            assert!(live.evidence(&saved.key(), bad).is_none());
        }
    }

    #[test]
    fn only_a_current_and_complete_trial_can_request_a_checkpoint() {
        let key = Key::of(RESULT, "r");
        for boot in ["", "second"] {
            assert!(Handoff::pending(&key, BODY.as_bytes(), boot).is_none());
        }
        for bad in [
            BODY.replace("running", "failed"),
            BODY.replace("rebooting", "staging"),
            BODY.replace("slot: B", "slot: Z"),
            BODY.replace("transfer: upload", ""),
            format!("{BODY}source: boot.Upgrade.v1.action/other\n"),
            format!("{BODY}slot: A\n"),
        ] {
            assert!(Handoff::pending(&key, bad.as_bytes(), "first").is_none());
        }
        let other = Key::of("boot.Try.v1.state", "r");
        assert!(Handoff::pending(&other, BODY.as_bytes(), "first").is_none());
    }
}
