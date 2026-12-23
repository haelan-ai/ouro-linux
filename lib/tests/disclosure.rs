// SPDX-License-Identifier: MPL-2.0

//! Work through every combination of grants before adding a transport.
use ouro::{
    Behavior,
    ring::disclosure::{Difference, Disclosure, Reader, Subject},
};

#[test]
fn navigation_inspection_and_activity_are_independent() {
    for mask in 0_u16..128 {
        let bit = |i: u32| mask & (1 << i) != 0;
        let (see, inspect, track) = (bit(0), bit(1), bit(2));
        let (sensitive, reveal, target, follow) = (bit(3), bit(4), bit(5), bit(6));
        let access = Disclosure::new(see, inspect, track);
        assert_eq!(access.visible(), see);
        assert_eq!(access.inspects(), see && inspect);
        assert_eq!(access.tracks(), see && track);
        assert_eq!(
            access.field(sensitive, reveal),
            see && inspect && (!sensitive || reveal)
        );
        assert_eq!(
            access.membership(sensitive, reveal),
            see && (!sensitive || reveal)
        );
        assert_eq!(access.link(target, follow), see && target && follow);
    }
}

#[test]
fn every_notice_reconstructs_the_next_view_without_a_private_sequence_number() {
    let mut previous = None;
    for next in [None, Some(0), Some(0), Some(1), None, None, Some(1)] {
        let notice = Difference::between(previous.as_ref(), next);
        assert_eq!(notice.is_none(), previous == next);
        previous = match notice {
            None => previous,
            Some(Difference::Appeared(value) | Difference::Changed(value)) => Some(value),
            Some(Difference::Lost) => None,
        };
        assert_eq!(previous, next);
    }
}

/// A gardener can learn which valves can be opened before being trusted
/// to open one. What anyone asked for stays between them and the valve.
#[test]
fn reading_describes_what_can_be_requested_and_never_what_was() {
    let access = |subject, primary: &str, limits: &[&str]| {
        let limits: Vec<_> = limits.iter().map(|line| vec![line.to_string()]).collect();
        Reader {
            current: true,
            owns: false,
            primary: &[primary.to_owned()],
            limits: &limits,
        }
        .access(subject)
    };
    let refill = "garden.Refill.v1.action";
    let described = Subject::Schema(refill, Behavior::Request);
    let requested = Subject::Value(refill, Behavior::Request);
    for (primary, limits, known) in [
        ("r", &[][..], true),
        ("r:garden", &[], true),
        ("r:garden.Refill", &[], true),
        ("x:garden.Refill", &[], true),
        ("w:garden", &[], false),
        ("r:garden.Meter", &[], false),
        ("r:orchard", &[], false),
        // Everyone must agree on the same operation.
        ("r", &["r:garden"], true),
        ("rx", &["r:garden", "r"], true),
        ("r", &["x:garden"], false),
        ("rx", &["r:garden", "x:garden"], false),
    ] {
        let description = access(described, primary, limits);
        assert_eq!(description.visible(), known, "{primary} {limits:?}");
        assert_eq!(description.inspects(), known, "{primary} {limits:?}");
        let request = access(requested, primary, limits);
        assert_eq!(request.visible(), primary == "x:garden.Refill");
        assert!(!request.inspects() && !request.tracks());
    }
    // A secret says what it holds only to a grant that names its kind.
    let passcode = Subject::Schema("garden.Passcode.v1.secret", Behavior::Secret);
    for (line, known) in [
        ("r", false),
        ("r:garden", false),
        ("x:garden.Passcode", false),
        ("r:garden.Passcode", true),
    ] {
        assert_eq!(access(passcode, line, &[]).visible(), known, "{line}");
    }
}
