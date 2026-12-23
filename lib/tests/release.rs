// SPDX-License-Identifier: MPL-2.0

mod common;
use common::DIGEST;
use ouro::{
    Address, Category, Change, Engine, Key, Launch, Record, Refusal, Release, Right, Schema, Shape,
    Value, VerifiedImage, library, standard,
};

const TY: &str = "garden.Light.v1.telemetry";
fn source() -> Address {
    Address::new(TY, "orchids")
}
fn image() -> VerifiedImage {
    VerifiedImage::check(b"", DIGEST).unwrap()
}
fn pulses() -> Key {
    Key::new("garden.light", "pulses", 1)
}
fn terms() -> Vec<ouro::Definition> {
    library! { "garden.light" {
        pulses(1): Category::Unit, "Pulses received.", [standard::count()];
    }}
}
fn schema() -> Schema {
    Schema::new(TY, "Light.").counter("pulses", pulses())
}
fn plan() -> Release {
    Release::default()
        .library(terms())
        .schema(schema().exclusive())
        .participant("meter", [Right::Claim(TY.into()), Right::Operate(source())])
}

fn launch(plan: Release, grants: &[Key]) -> Result<Launch, Refusal> {
    let expected = plan.measure(&image());
    Engine::launch(plan.verify(image(), expected, grants)?)
}

#[test]
fn the_image_terms_bindings_and_grants_must_match_the_approved_plan() {
    let expected = plan().measure(&image());
    let mut edited = terms();
    edited[0].description = "Different meaning.".into();
    for candidate in [
        Release::default()
            .library(terms())
            .schema(schema().exclusive().persistent())
            .participant("meter", [Right::Claim(TY.into()), Right::Operate(source())]),
        Release::default()
            .library(edited)
            .schema(schema().exclusive())
            .participant("meter", [Right::Claim(TY.into()), Right::Operate(source())]),
        Release::default()
            .library(terms())
            .schema(schema())
            .participant("meter", [Right::Claim(TY.into()), Right::Operate(source())]),
        Release::default()
            .library(terms())
            .schema(schema().exclusive())
            .participant("meter", [Right::Claim(TY.into()), Right::See(source())]),
        plan().participant("extra", []),
        plan().schema(Schema::new("garden.Test.v1.state", "State.").field("open", Shape::Flag)),
    ] {
        assert!(matches!(
            candidate.verify(image(), expected, &[pulses()]),
            Err(Refusal::ReleaseMismatch)
        ));
    }
    let abc = VerifiedImage::check(
        b"abc",
        [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ],
    )
    .unwrap();
    assert!(matches!(
        plan().verify(abc, expected, &[pulses()]),
        Err(Refusal::ReleaseMismatch)
    ));
    for wrong in [
        Key::new("garden", "pulses", 1),
        Key::new("garden.light", "pulses", 2),
    ] {
        assert!(matches!(launch(plan(), &[wrong]), Err(Refusal::Denied)));
    }
    assert!(matches!(launch(plan(), &[]), Err(Refusal::Denied)));
}

#[test]
fn a_checked_release_still_faces_the_ordinary_intake() {
    let again = plan().library(terms());
    let invalid = plan().participant("guest", [Right::Claim(standard::SYSTEM.into())]);
    let duplicate = plan().participant("steward", []);
    let missing = Release::default().schema(schema());
    for candidate in [
        again,
        missing,
        plan().library(vec![]),
        plan().schema(schema()),
    ] {
        assert!(matches!(
            launch(candidate, &[pulses()]),
            Err(Refusal::InvalidDefinition)
        ));
    }
    assert!(matches!(
        launch(invalid, &[pulses()]),
        Err(Refusal::InvalidGrant)
    ));
    assert!(matches!(
        launch(duplicate, &[pulses()]),
        Err(Refusal::InvalidPrincipal)
    ));
    let approved = standard::key("trace");
    let replace = library! { "foundation" {
        trace(1): Category::View, "Erase a law.", [];
    }};
    assert!(matches!(
        launch(Release::default().library(replace), &[approved]),
        Err(Refusal::InvalidDefinition)
    ));
}

#[test]
fn a_release_can_extend_the_vocabulary_without_issuing_stewardship_or_claims() {
    let Launch {
        mut engine,
        steward,
        participants,
    } = launch(plan(), &[pulses()]).unwrap();
    let meter = &participants["meter"];
    let all = engine.ring(&[&steward]).view();
    let boot = all.below(&Address::new(standard::SYSTEM, "foundation"));
    assert!(boot.get(&pulses().address()).is_some());
    assert!(boot.get(&schema().address()).is_some());
    assert_eq!(
        boot.get(&schema().address()).unwrap().fields()["exclusive"],
        Value::Flag(true)
    );
    assert_eq!(
        all.get(&Address::new(standard::SYSTEM, "ring"))
            .unwrap()
            .members()
            .count(),
        6
    );
    let digest: String = plan()
        .measure(&image())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        all.get(&Address::new(standard::MEASUREMENT, "engine"))
            .unwrap()
            .fields()["composition"],
        Value::Text(digest)
    );
    assert!(engine.history(meter).is_none());
    assert!(engine.ring(&[meter]).view().records().next().is_none());
    assert!(engine.enroll(meter, "guest").is_err());
    assert!(
        engine
            .apply(
                &[meter],
                Change::Grant("meter".into(), Right::See(source()))
            )
            .is_err()
    );
    let record = Change::put(Record::new(source()).with("pulses", Value::Count(3)));
    assert_eq!(
        engine.apply(&[meter], record.clone()).unwrap_err(),
        Refusal::Denied
    );
    let writer = engine.claim(meter, TY).unwrap();
    writer.apply(&mut engine, &[meter], record).unwrap();
    assert!(!engine.ring(&[meter]).may_operate(&source(), None));
    assert!(writer.ring(&engine, &[meter]).may_operate(&source(), None));
    let other = Key::new("garden.light", "other", 1);
    assert_eq!(
        engine
            .apply(
                &[&steward],
                Change::Grant("meter".into(), Right::Publish(other))
            )
            .unwrap_err(),
        Refusal::InvalidGrant
    );
}

#[test]
fn libraries_compose_in_order_and_cannot_install_new_enforcement_rules() {
    let quantity = Key::new("garden", "light", 1);
    let law = Key::new("garden", "guidance", 1);
    let first = library! { "garden" {
        light(1): Category::Quantity, "Light.", [standard::measurement()];
        guidance(1): Category::Rule("Local advice.".into()), "A local rule.", [];
    }};
    let second = library! { "garden.light" {
        pulses(1): Category::Unit, "Light pulses.", [quantity.clone()];
    }};
    let grants = [quantity, law.clone(), pulses()];
    let wrong = Release::default()
        .library(second.clone())
        .library(first.clone());
    assert!(matches!(
        launch(wrong, &grants),
        Err(Refusal::InvalidDefinition)
    ));
    let complete = Release::default().library(first).library(second);
    let Launch {
        engine, steward, ..
    } = launch(complete, &grants).unwrap();
    let all = engine.ring(&[&steward]).view();
    assert!(all.get(&law.address()).is_some());
    assert!(all.get(&pulses().address()).is_some());
    assert!(
        all.below(&Address::new(standard::SYSTEM, "ring"))
            .get(&law.address())
            .is_none()
    );
}

#[test]
fn a_standard_launch_and_bootstrap_share_the_same_readable_inventory() {
    let (base, owner) = common::start();
    let Launch {
        mut engine,
        steward,
        participants,
    } = launch(Release::default(), &[]).unwrap();
    assert_eq!(base.ring(&[&owner]).view(), engine.ring(&[&steward]).view());
    assert!(participants.is_empty());
    let reader = engine.enroll(&steward, "reader").unwrap();
    let address = Address::new(standard::MEASUREMENT, "engine");
    common::grant(&mut engine, &steward, &reader, Right::See(address.clone()));
    assert!(
        engine
            .ring(&[&reader])
            .view()
            .get(&address)
            .unwrap()
            .fields()
            .is_empty()
    );
}

#[test]
fn the_release_binds_every_counter_restriction_and_field_grant() {
    use ouro::Counter;
    let measure = |policy, right| {
        Release::default()
            .library(terms())
            .schema(Schema::new(TY, "Light.").counter_with("pulses", pulses(), policy))
            .participant("meter", [right])
            .measure(&image())
    };
    let policies = [
        Counter::default(),
        Counter {
            min: 1,
            ..Counter::default()
        },
        Counter::bounded(20),
        Counter {
            optional: true,
            ..Counter::default()
        },
        Counter {
            sensitive: true,
            ..Counter::default()
        },
        Counter {
            rate: Some("flow".into()),
            ..Counter::default()
        },
        Counter {
            rate: Some("frequency".into()),
            ..Counter::default()
        },
    ];
    let mut seen = std::collections::BTreeSet::new();
    for policy in policies {
        for grant in [
            Right::Inspect(source()),
            Right::Sensitive(source(), "pulses".into()),
            Right::Sensitive(source(), "other".into()),
        ] {
            assert!(seen.insert(measure(policy.clone(), grant)));
        }
    }
}
