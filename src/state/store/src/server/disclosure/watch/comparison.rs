// SPDX-License-Identifier: MPL-2.0

//! Compare two observations of one address. Vary the evidence separately
//! from the revision so we also exercise permission changes without writes.
use super::*;
use crate::Store;
use std::fmt::Write;

const LIGHT: &str = "garden.Light.v1.state";
const SOURCE: &str = "private/private.Soil.v1.state/bed";

fn grant(read: bool, target: bool, restricted: bool) -> Grant {
    let mut held = Grant::default();
    if read {
        held.permissions.push("r:garden.Light".into());
    }
    if target {
        held.permissions.push("r:private.Soil".into());
    }
    if restricted {
        held.limits.push(vec!["r:private.Soil".into()]);
    }
    held
}

fn columns(report: Option<&Record>) -> String {
    let Some(r) = report else {
        return "0\tfalse\t0".into();
    };
    let text = std::str::from_utf8(&r.spec).unwrap();
    let note = if text.contains("first") {
        1
    } else if text.contains("second") {
        2
    } else {
        assert!(text.contains(crate::sensitive::MASK));
        0
    };
    format!("{note}\t{}\t{}", text.contains(SOURCE), r.version)
}

#[test]
fn projection_cases() {
    let mut table = String::from("mask\tbefore\tlink\trevision\tafter\tlink\trevision\tnotice\n");
    for mask in 0_u16..1024 {
        let bit = |i: u32| mask & (1 << i) != 0;
        let s = Service {
            store: Arc::new(Store::new()),
            node: Node::default(),
            writers: Arc::default(),
        };
        let key = Key::new("garden", LIGHT, "bed");
        let mut schema = String::from(
            "description: A report.\nfields:\n  - name: note\n    type: text\n    description: Light at the canopy.\n",
        );
        if bit(2) {
            schema.push_str("    sensitive: true\n");
        }
        let db = &s.store;
        let writer = db.writer();
        db.claim_described(writer, &[key.collection()], &schema)
            .unwrap();
        let body = |note: &str| format!("note: {note}\nsource: {SOURCE}\n").into_bytes();
        let first = db.create(writer, key.clone(), body("first")).unwrap();
        let mut stream = s.subscription(Some(grant(bit(0), bit(3), false)));
        let start = if bit(6) { vec![first.clone()] } else { vec![] };
        let mut state = db.state();
        stream.project(&mut state, &Event::Snapshot(start)).unwrap();
        let before = columns(stream.shown.records.get(&key));

        // Supply the next effective rights directly in this model test.
        // The listener keeps its request and recomputes live claims instead.
        stream.grant = Some(grant(bit(1), bit(4), bit(9)));
        let mut next = first.clone();
        if bit(5) {
            next.spec = body("second");
        }
        if bit(8) {
            next.version += 1;
        }
        let event = if bit(7) {
            Event::Updated(next)
        } else {
            Event::Deleted(first)
        };
        let notice = match stream.project(&mut state, &event) {
            None => "quiet",
            Some(Event::Created(_)) => "appeared",
            Some(Event::Updated(_)) => "changed",
            Some(Event::Deleted(_)) => "lost",
            _ => unreachable!(),
        };
        let after = columns(stream.shown.records.get(&key));
        writeln!(table, "{mask}\t{before}\t{after}\t{notice}").unwrap();
    }
    if let Some(file) = std::env::var_os("PROJECTION_OUT") {
        std::fs::write(file, table).unwrap();
    }
}
