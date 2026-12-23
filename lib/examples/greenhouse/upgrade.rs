// SPDX-License-Identifier: MPL-2.0

//! Two copies of one greenhouse program have different responsibilities.
//! A person wants the next shift to observe the valve. What if a different
//! shift starts before we can check who actually took over?

use ouro::{
    Address, Release, Right, VerifiedImage,
    engine::upgrade::{
        Expected, Selection, Trial,
        lifecycle::{Attempt, Decision, Phase, Work, decide},
        persistence::{Access, Location, Writable, access},
    },
};

pub fn handoff(program: &VerifiedImage, base: &str) {
    // 1. Use the very same measured executable twice. Change just the
    // permission that comes with it. Each complete plan has its own digest.
    let valve = Address::new(super::VALVE, "shared");
    let fingerprint = |right| {
        let plan = Release::default().participant("attendant", [right]);
        plan.measure(program)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let watch = fingerprint(Right::See(valve.clone()));
    let operate = fingerprint(Right::Operate(valve));
    assert_ne!(watch, operate);

    // 2. The names below stand for evidence supplied by the greenhouse.
    // We simulate two independent trials to see both possible endings.
    let site = "east greenhouse";
    let trial = |delivery, request| {
        let report = Selection::new(base, &watch, delivery, "spare controller").unwrap();
        let staged = Expected::new(site, base, &watch)
            .staged(delivery, report.clone())
            .unwrap();
        staged
            .admit(request)
            .finish(&site, &request, &report, Trial::Committed)
            .unwrap()
    };
    // 3. Someone started the operating plan after our first trial. A
    // truthful observation of that plan cannot confirm the observer.
    assert!(trial("morning", 1).confirm(&site, &operate).is_none());
    // 4. This time the observer is still in place. Only this plan can
    // become our expectation for the next visit.
    let confirmed = trial("afternoon", 2).confirm(&site, &watch).unwrap();
    assert_eq!(confirmed.measurement(), watch);
    // A lost receipt must leave the first schedule in force until
    // the greenhouse has checked the original request.
    let mut attempt = Attempt::default();
    assert!(Phase::Serving.admits(Work::Transition));
    assert_eq!(attempt.submit(|| 2), Some(2));
    assert!(!Phase::Quiescing.admits(Work::Change));
    assert!(Phase::Quiescing.admits(Work::Essential));
    assert_eq!(decide(Ok::<Option<u8>, ()>(None), true), Decision::Observe);
    assert_eq!(attempt.submit(|| 3), None);
    assert!(matches!(
        decide(Ok::<_, ()>(Some(confirmed)), true),
        Decision::Confirmed(_)
    ));
    rollback();
    println!(
        "\nGreenhouse handoff\n  Same program, different grants. Only the observer's plan matched the approved trial."
    );
}

/// A new schedule format is useful only if the controller that reads it
/// stays in charge. A failed spare must leave tomorrow's schedule alone.
fn rollback() {
    fn save(_: Writable, schedule: &mut String, next: &str) {
        *schedule = next.to_owned();
    }

    let mut schedule = String::from("open at sunrise");
    let original = Location {
        id: "original",
        running: false,
        selected: true,
        trying: false,
    };
    let spare = Location {
        id: "spare",
        running: true,
        selected: false,
        trying: true,
    };
    match access(&[original, spare]) {
        Access::Current(permission) => save(permission, &mut schedule, "start=sunrise"),
        Access::Trial("spare") => {}
        _ => panic!("the spare should be on trial"),
    }
    let back = Location {
        running: true,
        ..original
    };
    assert!(matches!(access(&[back]), Access::Current(_)));
    assert_eq!(schedule, "open at sunrise");
    println!("  The spare failed its trial. The original controller still reads '{schedule}'.");
}
