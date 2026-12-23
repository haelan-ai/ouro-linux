// SPDX-License-Identifier: MPL-2.0

//! Repeat the same decisions as the portable Engine and the Lean model.
//! Start from the release's static definitions, then cross the wire with
//! a real document. Compare the writer held by the store after the call.
use super::*;
use protocol::foundation::{Definition, Key as StaticKey};
use std::fmt::Write;

const DROPS: Definition = Definition {
    key: StaticKey::new("garden", "drops", 1),
    category: Category::Unit,
    description: "Counted drops.",
    uses: &[standard::COUNT.key],
};

#[test]
fn release_schema_and_claim() {
    let mut rows = String::from("mask\tboot\tresolved\tclaimed\n");
    for mask in 0..512 {
        let (boot, resolved, claimed) = attempt(mask);
        writeln!(rows, "{mask}\t{boot}\t{resolved}\t{claimed}").unwrap();
    }
    if let Some(path) = std::env::var_os("SHARED_SCHEMA_OUT") {
        std::fs::write(path, rows).unwrap();
    }
}

fn attempt(mask: usize) -> (bool, bool, bool) {
    let mut batch = standard::ALL.to_vec();
    if mask & 1 != 0 {
        batch[0].description = "A different meaning.";
    }
    batch.push(DROPS);
    let catalog = Catalog::default().extend(&batch, |key| key != DROPS.key || mask & 2 == 0);
    assert_eq!(catalog.is_ok(), mask & 3 == 0);
    let Ok(catalog) = catalog else {
        return (false, false, false);
    };
    let facet = if mask & 16 != 0 {
        "action"
    } else if mask & 256 != 0 {
        "state"
    } else {
        "telemetry"
    };
    let ty = format!("garden.Meter.v1.{facet}");
    let collection = Collection::new("garden", &ty);
    let vocabulary = catalog.vocabulary().unwrap();
    let db = Store::from_vocabulary([], [collection.clone()], vocabulary).unwrap();
    let original = db.writer();
    let spare = db.writer();
    assert!(!db.is_claimed(&collection));

    let unit = if mask & 4 != 0 {
        StaticKey::new("garden", "drops", 2)
    } else if mask & 8 != 0 {
        standard::PERCENT.key
    } else {
        DROPS.key
    };
    let mut field = format!(
        "  - name: total\n    type: integer\n    description: Drops.\n    value: measurement\n    unit: {}\n    unit-definition: {}\n",
        unit.name,
        unit.address()
    );
    if mask & 64 != 0 {
        field.push_str("    meaning: garden.Definition.v1.definition/missing.v1\n");
    }
    let mut document = format!("description: Water delivered.\nfields:\n{field}");
    if mask & 32 != 0 {
        document.push_str(&field);
    }

    // Bootstrap establishes meaning only. The first successful claim
    // both resolves the description and installs an exclusive writer.
    let first = if mask & 128 != 0 { original } else { spare };
    let collections = std::slice::from_ref(&collection);
    let resolved = db.claim_described(first, collections, &document).is_ok();
    assert_eq!(resolved, mask & 124 == 0, "resolution at {mask}");
    let publication = Key::new("garden", &format!("{ty}.schema"), "default");
    assert_eq!(db.get(&publication).is_some(), resolved);
    if resolved && first == original {
        assert!(db.claim_described(spare, collections, &document).is_err());
    }
    assert_eq!(db.claimant(&collection), resolved.then_some(first));
    (true, resolved, db.claimant(&collection) == Some(spare))
}
