// SPDX-License-Identifier: MPL-2.0

//! Properties: something that must hold for every generated case. A case
//! that breaks one, or panics, is shrunk to the smallest case that still
//! does, and the failure names the seed that repeats it.

use std::{
    any::Any,
    cell::Cell,
    env,
    panic::{self, AssertUnwindSafe},
    sync::Once,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::rng::Rng;

/// A generated case: smaller cases to try in its place, and how to show
/// it in a failure.
pub trait Case: Clone {
    /// Cases a step smaller, such as one document fewer.
    fn shrink(&self) -> Vec<Self>;
    fn show(&self) -> String;
}

/// How many cases each property gets: `HARNESS_CASES`, or 5000.
pub fn cases() -> usize {
    env::var("HARNESS_CASES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(5000)
}

/// The run's seed: `HARNESS_SEED`, or a new one each run, so runs keep
/// finding new cases.
fn seed() -> u64 {
    env::var("HARNESS_SEED")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos() as u64)
        })
}

/// The most shrinking steps a failure gets.
const SHRINKS: usize = 10_000;

/// Checks that `holds` for [`cases`] cases from `generate`. A case fails
/// when `holds` gives a reason or panics; the smallest failing case found
/// by shrinking it is shown, with the seed.
pub fn property<T: Case>(
    name: &str,
    generate: impl Fn(&mut Rng) -> T,
    holds: impl Fn(&T) -> Result<(), String>,
) {
    property_with(name, cases(), generate, holds);
}

/// [`property`] with its own number of cases, for one whose cases are
/// slow, such as applies through a node's intake.
pub fn property_with<T: Case>(
    name: &str,
    cases: usize,
    generate: impl Fn(&mut Rng) -> T,
    holds: impl Fn(&T) -> Result<(), String>,
) {
    let seed = seed();
    let mut rng = Rng::new(seed);
    for n in 0..cases {
        let case = generate(&mut rng);
        if let Err(why) = attempt(&holds, &case) {
            let (case, why) = shrink(&holds, case, why);
            panic!(
                "{name} fails (case {n}, HARNESS_SEED={seed} repeats it): {why}\n\n{}",
                case.show()
            );
        }
    }
}

/// Smaller and smaller failing cases, until none of a case's smaller ones
/// fail.
fn shrink<T: Case>(
    holds: &impl Fn(&T) -> Result<(), String>,
    mut case: T,
    mut why: String,
) -> (T, String) {
    let mut steps = 0;
    'smaller: while steps < SHRINKS {
        for smaller in case.shrink() {
            steps += 1;
            if let Err(still) = attempt(holds, &smaller) {
                (case, why) = (smaller, still);
                continue 'smaller;
            }
        }
        break;
    }
    (case, why)
}

thread_local! {
    /// Whether this thread is trying a case, when a panic is a finding to
    /// report, not a message to print.
    static TRYING: Cell<bool> = const { Cell::new(false) };
}

/// `holds` on `case`, with a panic turned into its message.
fn attempt<T>(holds: &impl Fn(&T) -> Result<(), String>, case: &T) -> Result<(), String> {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if !TRYING.get() {
                previous(info);
            }
        }));
    });
    TRYING.set(true);
    let result = panic::catch_unwind(AssertUnwindSafe(|| holds(case)));
    TRYING.set(false);
    result.unwrap_or_else(|payload| Err(format!("panicked: {}", message(&*payload))))
}

fn message(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "something not text".to_owned())
}

/// Text is a case: shrunk a line, then a character, at a time.
impl Case for String {
    fn shrink(&self) -> Vec<Self> {
        let lines: Vec<&str> = self.split_inclusive('\n').collect();
        let mut smaller: Vec<String> = (0..lines.len())
            .map(|skip| {
                let mut kept = lines.clone();
                kept.remove(skip);
                kept.concat()
            })
            .collect();
        let chars: Vec<char> = self.chars().collect();
        smaller.extend((0..chars.len()).map(|skip| {
            let mut kept = chars.clone();
            kept.remove(skip);
            kept.into_iter().collect()
        }));
        smaller
    }

    fn show(&self) -> String {
        format!("{self:?}")
    }
}
