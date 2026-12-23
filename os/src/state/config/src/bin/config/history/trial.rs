// SPDX-License-Identifier: MPL-2.0

//! While the firmware is trying a release, the previous one may run
//! again on the very next start. Recovery may populate the live store.
//! Ordinary history writers, including the shutdown flush, stay closed.
//! The one exception is an audit of this exact trial going back.

use super::*;
use config::persistence::{Access, Writable, observe, slots};
use std::error::Error;
use store::{Phase, Record, client::same_trial};

const TRY: &str = "boot.Try.v1.state";

fn schema() -> Key {
    Key::new("boot", &format!("{TRY}.schema"), config::ONLY)
}

/// The outgoing release records the language it understands even for a
/// first upgrade, when there is no previous try. A candidate cannot
/// introduce a new declaration to the release it is returning to.
pub(super) fn reserve_diagnosis(
    store: &mut Client,
    records: &mut Snapshot,
    boot: &str,
) -> Result<(), Box<dyn Error>> {
    if pending(records, boot)
        .any(|(address, _)| key_of(address).is_some_and(|k| k.r#type == config::handoff::RESULT))
        && !records.contains_key(&schema().to_string())
    {
        let row = store.get(&schema())?.ok_or("missing trial declaration")?;
        let text = std::str::from_utf8(&row.spec)?;
        if row.phase != Phase::Active || Policy::read(text).is_none() {
            return Err("the trial writer has no persistence contract".into());
        }
        records.insert(
            schema().to_string(),
            store::Store::retained_declaration(text).into_owned(),
        );
    }
    Ok(())
}

/// Construct from the *disk* checkpoint, including salts and declarations.
/// No other row from the candidate and no retention pass can enter this cut.
fn diagnosis(
    saved: &Snapshot,
    slot: &str,
    row: &Record,
    contract: &Record,
    boot: &str,
) -> Option<(Snapshot, Handoff)> {
    let key = Key::of(TRY, slot);
    if row.key != key
        || row.phase != Phase::Active
        || contract.key != schema()
        || contract.phase != Phase::Active
        || saved.get(&contract.key.to_string())?.as_str()
            != store::Store::retained_declaration(std::str::from_utf8(&contract.spec).ok()?)
    {
        return None;
    }
    Policy::read(std::str::from_utf8(&contract.spec).ok()?)?;
    let handoff = Handoff::pending(&key, &row.spec, boot)?;
    let fields = store::Read::declaration(&row.spec)?;
    let trial = fields.get("trial")?.as_str()?;
    let (origin, id) = trial.split_once('/')?;
    if origin == boot {
        return None;
    }
    let result = Key::of(config::handoff::RESULT, id);
    let body = saved.get(&result.to_string())?.as_bytes();
    Handoff::pending(&result, body, origin)?;
    let request = store::Read::declaration(body)?;
    let field = |k| request.get(k)?.as_str();
    let selected = protocol::upgrade::Selection::new(
        field("release")?,
        field("measurement")?,
        field("transfer")?,
        field("slot")?,
    )?;
    if selected.slot() != slot || !same_trial(&row.spec, trial, &selected) {
        return None;
    }
    let mut records = saved.clone();
    records.insert(
        key.to_string(),
        std::str::from_utf8(&row.spec).ok()?.to_owned(),
    );
    Some((records, handoff))
}

pub(super) struct Gate<'a> {
    pub window: &'a mut window::Window,
    pub chain: &'a mut Chain,
    pub region: &'a mut Region,
    pub history: &'a mut History,
    pub trust: &'a mut Client,
    pub value: &'a mut [u8; 32],
    pub store: &'a mut Client,
    pub boot: &'a str,
}

impl Gate<'_> {
    pub fn await_selection(
        &mut self,
        saved: Snapshot,
        trusted: Option<Hash>,
    ) -> Result<Option<Writable>, Box<dyn Error>> {
        let mut announced = false;
        let mut returning = false;
        while !STOP.load(std::sync::atomic::Ordering::SeqCst) {
            if !returning {
                let rows = self.store.list(&slots())?;
                match observe(&rows) {
                    Access::Current(permission) => return Ok(Some(permission)),
                    Access::Unknown => {}
                    Access::Trial(slot) => {
                        if !announced {
                            println!("config: protecting shared state during trial of slot {slot}");
                            announced = true;
                        }
                        if let Some(row) = self.store.get(&Key::of(TRY, slot))?
                            && store::Read::of(&row.spec).get("phase") == Some("went-back")
                            && let Some(contract) = self.store.get(&schema())?
                            && let Some((records, handoff)) =
                                diagnosis(&saved, slot, &row, &contract, self.boot)
                            && let Some(base) = trusted
                        {
                            self.audit(base, records, handoff)?;
                            returning = true;
                        }
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        // Shutdown can happen before the slot report or during the trial.
        // The final frame names the same state, never the live working set.
        extend_frame(
            self.chain,
            self.region,
            self.history,
            self.trust,
            self.value,
            Kind::Down {
                boot: self.boot.to_owned(),
            },
        )?;
        Ok(None)
    }

    fn audit(
        &mut self,
        base: Hash,
        records: Snapshot,
        handoff: Handoff,
    ) -> Result<(), Box<dyn Error>> {
        let change = self
            .history
            .change(&base)
            .ok_or("missing rollback checkpoint")?;
        let config = self.history.recovery_tree(&change.tree)?;
        let head = self.history.head();
        let anchor = head.map_or(self.chain.anchor, |h| self.chain.before_of(&h));
        let Some((hash, objects)) = self.history.record(
            &config,
            protocol::history::Header {
                requester: "the node".to_owned(),
                time: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
                records: Some(records),
                ..Default::default()
            },
        ) else {
            return Ok(());
        };
        self.chain.add(hash);
        self.region.keep(self.history, head, anchor, &objects)?;
        checkpoint_now(
            self.chain,
            self.region,
            self.history,
            self.trust,
            self.value,
        )?;
        if !confirmed(self.chain, hash, self.trust.history_indexes()?.1) {
            return Err("the TPM did not confirm the rollback checkpoint".into());
        }
        self.window
            .publish(self.store, self.history, &hash, self.chain)?;
        self.trust.extend_history(hash.0)?;
        let change = self.history.change(&hash).ok_or("missing rollback audit")?;
        put(
            self.store,
            handoff.key(),
            handoff.receipt(change.number, Hash(*self.value)),
        )?;
        println!("config: recorded the rollback without replacing shared state");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = "class: state\npersist: yes\n";
    const REQUEST: &str = "phase: running\nstep: rebooting\nslot: B\nboot: before\nrelease: base\nmeasurement: stamp\ntransfer: upload\n";
    const RESULT: &str = "phase: went-back\nlast-seen: 42\ntrial: before/id\nimage: base\nmeasurement: stamp\ntransfer: upload\nwhy: missing program\n";

    fn record(key: Key, body: &str) -> Record {
        Record {
            key,
            spec: body.as_bytes().to_vec(),
            phase: Phase::Active,
            version: 1,
            finalizers: vec![],
        }
    }

    fn saved() -> Snapshot {
        let memory = "garden.Memory.v1.state";
        [
            (
                format!("{memory}/sunflowers"),
                "note: preserve\nsalt: unchanged\n".into(),
            ),
            (format!("{memory}.schema"), SCHEMA.into()),
            (schema().to_string(), SCHEMA.into()),
            (
                Key::of(config::handoff::RESULT, "id").to_string(),
                REQUEST.into(),
            ),
        ]
        .into()
    }

    #[test]
    fn a_trial_can_leave_its_diagnosis_without_replacing_the_prior_state() {
        let before = saved();
        let key = Key::of(TRY, "B");
        let (after, _) = diagnosis(
            &before,
            "B",
            &record(key.clone(), RESULT),
            &record(schema(), SCHEMA),
            "now",
        )
        .unwrap();
        let config: Snapshot = [(
            "garden.Valve.v1.configuration".into(),
            "open: true\n".into(),
        )]
        .into();
        let mut history = History::new();
        for records in [before.clone(), after] {
            history
                .record(
                    &config,
                    protocol::history::Header {
                        records: Some(records),
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        let head = history.head().unwrap();
        let mut restarted = History::new();
        for object in history.snapshot(&head) {
            restarted.insert(&object).unwrap();
        }
        let mut restored = restarted.recovery_snapshot(&head).unwrap();
        assert_eq!(restored.remove(&key.to_string()).as_deref(), Some(RESULT));
        assert_eq!(restored, before);
        assert_eq!(
            restarted
                .recovery_tree(&restarted.change(&head).unwrap().tree)
                .unwrap(),
            config
        );
    }

    #[test]
    fn a_diagnosis_cannot_introduce_a_declaration_or_report_a_different_trial() {
        let mut saved = saved();
        let key = Key::of(TRY, "B");
        let row = record(key.clone(), RESULT);
        let contract = record(schema(), SCHEMA);
        for other in [
            RESULT.replace("before/", "now/"),
            RESULT.replace("/id", "/other"),
            RESULT.replace("stamp", "older"),
            RESULT.replace("upload", "different"),
            RESULT.replace("base", "another"),
            RESULT.replace("went-back", "trying"),
        ] {
            assert!(
                diagnosis(&saved, "B", &record(key.clone(), &other), &contract, "now").is_none()
            );
        }
        assert!(diagnosis(&saved, "A", &row, &contract, "now").is_none());
        assert!(
            diagnosis(
                &saved,
                "B",
                &row,
                &record(schema(), &format!("{SCHEMA}other: field\n")),
                "now"
            )
            .is_none()
        );
        saved.remove(&schema().to_string());
        assert!(diagnosis(&saved, "B", &row, &contract, "now").is_none());
    }
}
