// SPDX-License-Identifier: MPL-2.0

//! What new observation could distinguish attempts that look alike?
//! Only comparison results cross the boundary into the investigator.

mod study;

use std::collections::BTreeSet;

const PAIRS: [(usize, usize); 3] = [(0, 1), (0, 2), (1, 2)];
const ALL: u8 = 0b111;

// One bit per pair of historical attempts, or per match against the
// current attempt. Only the instrument sees the original values.
fn comparisons<T: Eq>(values: &[T; 4]) -> [u8; 2] {
    let mut past = 0;
    let mut current = 0;
    for (i, &(a, b)) in PAIRS.iter().enumerate() {
        past |= u8::from(values[a] == values[b]) << i;
        current |= u8::from(values[i] == values[3]) << i;
    }
    [past, current]
}

#[derive(Clone, Copy)]
struct Evidence {
    // Three conclusive results for separate attempts with the same
    // original description. No result for attempt four.
    successes: u8,
    past: [Option<u8>; 2],
    current: [Option<u8>; 2],
}

impl Evidence {
    fn gaps(&self) -> u8 {
        let mut gaps = 0;
        for (i, &(a, b)) in PAIRS.iter().enumerate() {
            if ((self.successes >> a) ^ (self.successes >> b)) & 1 != 0 {
                gaps |= 1 << i;
            }
        }
        gaps
    }

    // Every pair with opposite outcomes requires a distinction.
    fn fits(&self, fields: u8) -> bool {
        let mut unresolved = self.gaps();
        for (i, same) in self.past.iter().enumerate() {
            if fields & (1 << i) != 0 {
                let Some(equal) = same else { return false };
                unresolved &= equal;
            }
        }
        unresolved == 0
    }

    fn next(&self, fields: u8) -> String {
        let mut matches = ALL;
        let mut missing = 0;
        for (i, comparison) in self.current.iter().enumerate() {
            if fields & (1 << i) != 0 {
                match comparison {
                    Some(same) => matches &= same,
                    None => missing |= 1 << i,
                }
            }
        }
        if matches == 0 {
            return "?".into();
        }
        if missing != 0 {
            return format!("ask{missing}");
        }
        // Valid comparisons against a fitting rule can only match one
        // verdict. Refuse to infer a verdict from incoherent comparisons.
        match matches & self.successes {
            0 => "N".into(),
            yes if yes == matches => "Y".into(),
            _ => "?".into(),
        }
    }

    fn assess(&self) -> String {
        let mut minimal = Vec::new();
        let mut full = 0;
        for fields in 0..4 {
            if self.fits(fields) {
                full |= fields;
                if !minimal.iter().any(|&other| other & !fields == 0) {
                    minimal.push(fields);
                }
            }
        }
        if minimal.is_empty() {
            return "-\t-".into();
        }
        let rules = minimal
            .iter()
            .map(|&fs| format!("{fs}={}", self.next(fs)))
            .collect::<Vec<_>>()
            .join(",");
        format!("{rules}\t{}", self.next(full))
    }
}

// Generate equality patterns independently by taking all assignments
// of four values and renaming each in order of its first occurrence.
fn patterns() -> BTreeSet<[u8; 4]> {
    (0..256)
        .map(|mut assignment| {
            let mut seen = Vec::new();
            std::array::from_fn(|_| {
                let value = assignment % 4;
                assignment /= 4;
                if !seen.contains(&value) {
                    seen.push(value);
                }
                seen.iter().position(|&v| v == value).unwrap() as u8
            })
        })
        .collect()
}

fn label(values: &[u8; 4]) -> String {
    values.iter().map(|v| char::from(b'0' + v)).collect()
}

// Only the scorer has all four original contexts. After the investigator
// predicts, try each outcome and check the grouping directly on all pairs.
fn check_fourth(evidence: Evidence, route: &[u8; 4], space: &[u8; 4]) {
    for fields in 0..4 {
        if !evidence.fits(fields) {
            continue;
        }
        let forecast = evidence.next(fields);
        for (answer, result) in [("Y", 1), ("N", 0)] {
            let outcomes = evidence.successes | (result << 3);
            let fits = (0..4).all(|i| {
                (0..i).all(|j| {
                    (fields & 1 != 0 && route[i] != route[j])
                        || (fields & 2 != 0 && space[i] != space[j])
                        || (outcomes >> i) & 1 == (outcomes >> j) & 1
                })
            });
            assert_eq!(fits, forecast == "?" || forecast == answer);
        }
    }
}

pub fn compare() {
    study::exercise();
    let patterns = patterns();
    assert_eq!(patterns.len(), 15);
    println!("reports\troute\tspace\tpast\tcurrent\tgaps\trules\tfull");
    for successes in 0..=ALL {
        let reports: String = (0..3)
            .map(|i| if successes & (1 << i) != 0 { 'Y' } else { 'N' })
            .collect();
        for r in &patterns {
            for s in &patterns {
                let columns = [comparisons(r), comparisons(s)];
                let disclose = |grants: u8, column: usize| {
                    std::array::from_fn(|i| (grants & (1 << i) != 0).then(|| columns[i][column]))
                };
                for past in 0..4 {
                    for current in 0..4 {
                        let evidence = Evidence {
                            successes,
                            past: disclose(past, 0),
                            current: disclose(current, 1),
                        };
                        if past == 3 && current == 3 {
                            check_fourth(evidence, r, s);
                        }
                        println!(
                            "{reports}\t{}\t{}\t{past}\t{current}\t{}\t{}",
                            label(r),
                            label(s),
                            evidence.gaps(),
                            evidence.assess()
                        );
                    }
                }
            }
        }
    }
}
