// SPDX-License-Identifier: MPL-2.0

//! Which boot may replace the state that the previous release needs?
//! Configuration and history use the same nonpersistent observations.
//! Restoring the previous state does not authorize a replacement.

pub use protocol::upgrade::persistence::{Access, Writable};
use protocol::upgrade::persistence::{Location, access};
use store::{Collection, Key, Phase, Read, Record, Store};

pub(crate) const WAITING: &str =
    "shared state is read-only until boot confirms the running slot is committed";

/// The boot writer obtains these from firmware on this boot. These
/// observations must never be reconstructed from an older checkpoint.
pub fn slots() -> Collection {
    Collection::of("boot.Slot.v1.state")
}

fn location(row: &Record) -> Option<Location<'_>> {
    if row.phase != Phase::Active || row.key.collection() != slots() {
        return None;
    }
    let fields = Read::declaration(&row.spec)?;
    let flag = |key| fields.get(key)?.as_str()?.parse().ok();
    Some(Location {
        id: &row.key.id,
        running: flag("booted")?,
        selected: flag("committed")?,
        trying: flag("trying")?,
    })
}

/// Missing, malformed and contradictory observations keep the barrier shut.
pub fn observe(rows: &[Record]) -> Access<'_> {
    match rows.iter().map(location).collect::<Option<Vec<_>>>() {
        Some(reports) => access(&reports),
        None => Access::Unknown,
    }
}

pub(crate) fn admits(store: &Store) -> bool {
    let rows = store.list(&slots());
    matches!(observe(&rows), Access::Current(_))
        || (rows.is_empty()
            && store
                .get(&Key::only(crate::SAVED))
                .is_some_and(|row| crate::handoff::live_media(&row)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(id: &str, running: bool, selected: bool) -> Record {
        Record {
            key: Key::of("boot.Slot.v1.state", id),
            spec: format!(
                "booted: {running}\ncommitted: {selected}\ntrying: {}\n",
                running && !selected
            )
            .into_bytes(),
            phase: Phase::Active,
            version: 1,
            finalizers: vec![],
        }
    }

    #[test]
    fn incomplete_and_conflicting_reports_never_open_the_disk() {
        assert_eq!(observe(&[]), Access::Unknown);
        assert_eq!(observe(&[slot("B", true, false)]), Access::Unknown);
        let mut rows = [slot("A", false, true), slot("B", true, false)];
        assert_eq!(observe(&rows), Access::Trial("B"));
        rows[1] = slot("B", true, true);
        assert_eq!(observe(&rows), Access::Unknown);
        rows[0] = slot("A", false, false);
        assert!(matches!(observe(&rows), Access::Current(_)));
        rows[1].spec.extend_from_slice(b"trying: false\n");
        assert_eq!(observe(&rows), Access::Unknown);
        rows[1] = slot("B", true, true);
        rows[1].phase = Phase::Deleting;
        assert_eq!(observe(&rows), Access::Unknown);
        rows[1] = slot("B", true, true);
        rows[1].key = store::Key::new("other", &rows[1].key.r#type, &rows[1].key.id);
        assert_eq!(observe(&rows), Access::Unknown);
    }
}
