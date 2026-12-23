// SPDX-License-Identifier: MPL-2.0

//! Carry a release vocabulary, a meter's contract and two potential
//! writers through the actual Engine. The comparison varies each input
//! independently. See proofs/Cases/Schema.lean for the corresponding model.
use ouro::{
    Behavior, Category, Counter, Definition, Engine, Key, Release, Right, Schema, VerifiedImage,
    foundation::Vocabulary, standard,
};

pub fn compare() {
    println!("mask\tboot\tresolved\tclaimed");
    for mask in 0..512 {
        let (boot, resolved, claimed) = attempt(mask);
        println!("{mask}\t{boot}\t{resolved}\t{claimed}");
    }
}

fn attempt(mask: usize) -> (bool, bool, bool) {
    // 1. A modified prelude or a missing publisher grant stops bootstrap.
    let drops = Key::new("garden", "drops", 1);
    let added =
        Definition::new(drops.clone(), Category::Unit, "Counted drops.").using(standard::count());
    let mut batch = standard::library();
    if mask & 1 != 0 {
        batch[0].description = "A different meaning.".into();
    }
    batch.push(added.clone());
    let Some(language) = Vocabulary::bootstrap(&batch, |key| key != &drops || mask & 2 == 0) else {
        return (false, false, false);
    };

    // 2. Supply a measurement and a real observation operation. One
    // case deliberately labels that operation as an action.
    let unit = if mask & 4 != 0 {
        Key::new("garden", "drops", 2)
    } else if mask & 8 != 0 {
        standard::percent()
    } else {
        drops.clone()
    };
    let facet = if mask & 16 != 0 {
        "action"
    } else if mask & 256 != 0 {
        "state"
    } else {
        "telemetry"
    };
    let ty = format!("garden.Meter.v1.{facet}");
    let nature = if mask & 64 != 0 {
        Key::new("garden", "missing", 1)
    } else {
        standard::measurement()
    };
    let mut schema = Schema::new(&ty, "Water delivered.")
        .exclusive()
        .facet(standard::key(facet), Behavior::Observation)
        .measured("total", nature, unit.clone(), Some(Counter::default()));
    if mask & 32 != 0 {
        schema = schema.counter("total", unit);
    }
    let resolved = language
        .resolve(schema.contract().unwrap(), |_| true)
        .is_ok();

    // 3. Independently launch the Engine with the proposed schema.
    // An invalid description must prevent even the first credential
    // from escaping. A valid one gives neither writer the collection.
    let plan = Release::default()
        .library(vec![added])
        .schema(schema)
        .participant("original", [Right::Claim(ty.clone())])
        .participant("spare", [Right::Claim(ty.clone())]);
    let image = VerifiedImage::check(b"abc", super::ABC).unwrap();
    let expected = plan.measure(&image);
    let launch = Engine::launch(plan.verify(image, expected, &[drops]).unwrap());
    assert_eq!(
        resolved,
        launch.is_ok(),
        "different admission at mask {mask}"
    );
    let Ok(mut launch) = launch else {
        return (true, false, false);
    };
    if mask & 128 != 0 {
        launch
            .engine
            .claim(&launch.participants["original"], &ty)
            .unwrap();
    }
    let claimed = launch
        .engine
        .claim(&launch.participants["spare"], &ty)
        .is_ok();
    (true, true, claimed)
}
