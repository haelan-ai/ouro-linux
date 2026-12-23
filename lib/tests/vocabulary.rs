// SPDX-License-Identifier: MPL-2.0

//! The language can be checked before any writers exist. These tests
//! compare its records with a live Engine and probe the limits of that check.
use ouro::{
    Behavior, Category, Definition, Key,
    foundation::{
        Vocabulary,
        contract::{Binding, Contract, Invalid, Meaning},
        declaration,
    },
    standard::{self, terms},
};

fn language() -> Vocabulary {
    Vocabulary::bootstrap(&standard::library(), |_| true).unwrap()
}

#[test]
fn every_declared_term_is_published_once_in_prerequisite_order() {
    let groups = [
        terms::RULES,
        terms::FACETS,
        terms::QUESTIONS,
        terms::MEASUREMENTS,
        terms::STATEMENTS,
    ];
    assert_eq!(terms::ALL, groups.concat());
    let seed = standard::library();
    for n in 0..seed.len() {
        assert!(Vocabulary::bootstrap(&seed[..n], |_| true).is_none());
        assert!(Vocabulary::bootstrap(&seed, |key| *key != seed[n].key).is_none());
    }
    // Even independent entries have fixed positions in the release.
    let mut reordered = seed;
    reordered.swap(0, 1);
    assert!(Vocabulary::bootstrap(&reordered, |_| true).is_none());
}

#[test]
fn a_quantity_has_the_same_visible_parent_as_its_checked_definition() {
    let volume = declaration::Definition {
        key: declaration::Key::new("garden", "volume", 1),
        category: Category::Quantity,
        description: "Volume of water.",
        uses: &[],
    };
    assert_eq!(volume.dependencies(), &[terms::READING.key]);
    let entry = volume.candidate().unwrap();
    assert_eq!(entry.uses, [standard::measurement()].into());
    let duplicate = declaration::Definition {
        uses: &[terms::READING.key, terms::READING.key],
        ..volume
    };
    assert!(duplicate.candidate().is_none());
    let base = language();
    assert!(
        base.extend(&[entry.clone(), entry.clone()], |_| true)
            .is_none()
    );
    assert!(base.get(&entry.key).is_none());
    let next = base.extend(std::slice::from_ref(&entry), |_| true).unwrap();
    assert_eq!(next.get(&entry.key), Some(&entry));
}

#[test]
fn an_unreadable_quantity_is_indistinguishable_from_a_missing_unit() {
    let drops = Key::new("garden", "drops", 1);
    let unit = Definition::new(drops.clone(), Category::Unit, "Drops.").using(standard::count());
    let base = language();
    let extended = base.extend(&[unit], |_| true).unwrap();
    let mut schema = Contract {
        description: "Water delivered.".into(),
        behavior: Behavior::Observation,
        facet: Some(terms::TELEMETRY.key.into()),
        fields: vec![Binding {
            name: "total".into(),
            meaning: Meaning::Measurement {
                nature: standard::measurement(),
                unit: Some(drops),
                counter: true,
            },
            comparison: None,
        }],
    }
    .describe("garden.east.Meter.v1.telemetry");
    let missing = base.resolve(schema.clone(), |_| true);
    assert_eq!(missing, Err(Invalid::Unit));
    assert_eq!(
        extended.resolve(schema.clone(), |k| k != &standard::count()),
        missing
    );
    // With all of the terms visible, the missing comparison is now the
    // only reason to refuse this hand-built candidate.
    assert_eq!(
        extended.resolve(schema.clone(), |_| true),
        Err(Invalid::Comparison)
    );
    let contract = &mut schema.fields;
    contract.fields[0].comparison = Some(ouro::Comparison::Sample);
    assert!(extended.resolve(schema, |_| true).is_ok());
}

#[test]
fn a_name_cannot_choose_the_operation() {
    let language = language();
    let mut proposal = Contract {
        description: "Observe a meter.".into(),
        behavior: Behavior::Observation,
        facet: None,
        fields: vec![],
    };
    let name = "garden.Meter.v1.action";
    let unbound = language
        .resolve(proposal.clone().describe(name), |_| true)
        .unwrap();
    assert_eq!(unbound.record().fields.behavior, Behavior::Observation);
    proposal.facet = Some(terms::ACTION.key.into());
    assert_eq!(
        language.resolve(proposal.clone().describe(name), |_| true),
        Err(Invalid::Facet)
    );
    proposal.behavior = Behavior::Request;
    for invalid in [
        "garden.Meter.v01.action",
        "garden.meter.v1.action",
        "garden.Meter.v1.check",
    ] {
        assert_eq!(
            language.resolve(proposal.clone().describe(invalid), |_| true),
            Err(Invalid::Facet)
        );
    }
    assert!(language.resolve(proposal.describe(name), |_| true).is_ok());
}
