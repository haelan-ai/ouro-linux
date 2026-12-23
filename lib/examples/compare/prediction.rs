// SPDX-License-Identifier: MPL-2.0

//! A probe can travel a different path from the application. Keep the
//! predictions fixed across every possible pair of instrument reports.
//! This exercises the public Engine offline. No network traffic is sent.

mod trial;

use trial::Plan;

// Each bit names a model. Each column names a test in the order
// probe A, probe B, application A, application B.
fn forecasts() -> [u64; 4] {
    let models = [
        [true, false, true, false],  // B fails locally
        [true, false, true, false],  // B fails upstream
        [false, true, false, true],  // only B works
        [true, false, false, true],  // probe and application paths differ
        [true, false, false, false], // neither application path works
        [true, true, true, true],    // both work
    ];
    let mut columns = [0; 4];
    for (i, model) in models.iter().enumerate() {
        for (col, positive) in columns.iter_mut().zip(model) {
            *col |= u64::from(*positive) << i;
        }
    }
    columns
}

const REPORTS: [char; 5] = ['.', '?', 'Y', 'N', '!'];

// The two writers describe the same event. A timeout is distinct
// from a conclusive negative in this simulated instrument.
fn instrument(report: char, second: bool) -> u64 {
    match report {
        '.' => 0,
        '?' => 1,
        'Y' => 2,
        'N' => 3,
        '!' => {
            if second {
                3
            } else {
                2
            }
        }
        _ => unreachable!(),
    }
}

fn reconcile(first: u64, second: u64) -> char {
    match (first, second) {
        (0, 0) => '.',
        (1, 1) => '?',
        (2, 2) => 'Y',
        (3, 3) => 'N',
        (2, 3) | (3, 2) => '!',
        _ => unreachable!("outside the instrument protocol"),
    }
}

fn run(plan: Plan, script: [char; 4]) -> ([u64; 4], [char; 4]) {
    let trial = plan.observe([false, true].map(|second| script.map(|r| instrument(r, second))));
    let [columns, first, second] = trial.review().unwrap();
    let reports = std::array::from_fn(|i| reconcile(first[i], second[i]));
    (columns, reports)
}

fn survivors(mut live: u64, columns: [u64; 4], reports: [char; 4]) -> Option<u64> {
    for (report, yes) in reports.into_iter().zip(columns) {
        match report {
            'Y' => live &= yes,
            'N' => live &= !yes,
            '.' | '?' => {}
            '!' => return None,
            _ => unreachable!(),
        }
    }
    Some(live)
}

// Replay the two old observations to select new candidates. Only the
// third, previously untried test can judge their new predictions.
fn check_revision_of_models(columns: [u64; 4]) {
    let (local, east, split, blocked) = (1, 4, 8, 16);
    let initial = local | east;
    let file = |models| Plan::file(columns.map(|yes| yes & models));
    let (original, probe) = run(file(initial), ['Y', '.', '.', '.']);
    let candidate = survivors(initial, original, probe).unwrap();
    assert_eq!(candidate, local);
    let (prediction, failed) = run(file(candidate), ['.', '.', 'N', '.']);
    assert_eq!(survivors(candidate, prediction, failed), Some(0));

    let expanded = initial | split | blocked;
    let fit = survivors(expanded, columns, probe).unwrap();
    let revised = survivors(fit, columns, failed).unwrap();
    assert_eq!(revised, split | blocked);
    for (reply, expected) in [('Y', split), ('N', blocked), ('?', revised)] {
        let (prediction, fresh) = run(file(revised), ['.', '.', '.', reply]);
        assert_eq!(survivors(revised, prediction, fresh), Some(expected));
    }
}

fn compare_run(plan: Plan, script: [char; 4]) {
    let (columns, reports) = run(plan, script);
    let label: String = reports.iter().collect();

    // Evaluate every nonempty starting set against the very same run.
    for prior in 1..64 {
        let Some(live) = survivors(prior, columns, reports) else {
            println!("{label}\t{prior}\tdisputed\t-\t-\t-\t-");
            continue;
        };
        if live == 0 {
            println!("{label}\t{prior}\treopen\t0\t-\t-\t-");
            continue;
        }

        let mut tests = 0;
        let mut repairs = 0;
        let mut challenges = ['.'; 4];
        for (i, yes) in columns.iter().enumerate() {
            let agree = live & yes;
            if agree != 0 && agree != live {
                tests |= 1 << i;
            } else if matches!(reports[i], '.' | '?') {
                // A unanimous prediction gives us a different reason
                // to test. The opposite verdict would rule out everyone.
                challenges[i] = if agree == 0 { 'Y' } else { 'N' };
            }
            // Both host exceptions are permitted in this example.
            if i >= 2 && agree == live {
                repairs |= 1 << (i - 2);
            }
        }
        let decision = if repairs != 0 {
            "recommend"
        } else if live & (columns[2] | columns[3]) == 0 {
            "neither"
        } else {
            "open"
        };
        let challenges: String = challenges.iter().collect();
        println!("{label}\t{prior}\t{decision}\t{live}\t{repairs}\t{tests}\t{challenges}");
    }
}

pub fn compare() {
    let columns = forecasts();
    trial::check_revisions(columns);
    check_revision_of_models(columns);
    println!("reports\tprior\tdecision\tsurvivors\trepairs\ttests\tchallenges");
    for a in REPORTS {
        for b in REPORTS {
            for c in REPORTS {
                for d in REPORTS {
                    compare_run(Plan::file(columns), [a, b, c, d]);
                }
            }
        }
    }
}
