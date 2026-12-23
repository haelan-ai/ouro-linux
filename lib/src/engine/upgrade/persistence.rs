// SPDX-License-Identifier: MPL-2.0

//! A trial can recover the previous release's records and run with them.
//! Its changes become eligible for persistence only after the host
//! confirms that the running installation is the durable selection.

/// One of the locations in an authenticated observation. The host checks
/// the durable selector and invalidates observations at restart.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Location<'a> {
    /// Opaque location in this installation.
    pub id: &'a str,
    /// The host observed execution here.
    pub running: bool,
    /// The host read back this selection for subsequent starts.
    pub selected: bool,
    /// Execution here is provisional.
    pub trying: bool,
}

/// Permission for an ordinary snapshot, scoped to this boot.
#[derive(Debug, Eq, PartialEq)]
pub struct Writable(());

/// No passage of time turns missing or contradictory reports into a commit.
#[derive(Debug, Eq, PartialEq)]
pub enum Access<'a> {
    /// Recovery may read the prior checkpoint.
    Unknown,
    /// Only the trial's own failure can be recorded against the prior state.
    Trial(&'a str),
    /// The current selection may save application changes.
    Current(Writable),
}

/// Require a unique running and a unique selected location. A report
/// of a trial alone cannot identify a fallback.
pub fn access<'a>(reports: &[Location<'a>]) -> Access<'a> {
    let mut selected = None;
    let mut running = None;
    for (index, report) in reports.iter().enumerate() {
        if report.id.trim().is_empty()
            || reports[..index].iter().any(|r| r.id == report.id)
            || report.trying != (report.running && !report.selected)
            || (report.selected && selected.replace(report.id).is_some())
            || (report.running && running.replace(report.id).is_some())
        {
            return Access::Unknown;
        }
    }
    match (running, selected) {
        (Some(a), Some(b)) if a == b => Access::Current(Writable(())),
        (Some(id), Some(_)) => Access::Trial(id),
        _ => Access::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_unique_running_selected_location_can_save() {
        let row = |id, bits: u8| Location {
            id,
            running: bits & 1 != 0,
            selected: bits & 2 != 0,
            trying: bits & 4 != 0,
        };
        for a in 0..8 {
            for b in 0..8 {
                let expected = match (a, b) {
                    (3, 0) | (0, 3) => Access::Current(Writable(())),
                    (5, 2) => Access::Trial("a"),
                    (2, 5) => Access::Trial("b"),
                    _ => Access::Unknown,
                };
                assert_eq!(access(&[row("a", a), row("b", b)]), expected);
                assert_eq!(access(&[row("a", a), row("a", b)]), Access::Unknown);
            }
        }
        assert_eq!(access(&[]), Access::Unknown);
        assert_eq!(access(&[row("", 3)]), Access::Unknown);
        assert!(matches!(access(&[row("a", 3)]), Access::Current(_)));
    }
}
