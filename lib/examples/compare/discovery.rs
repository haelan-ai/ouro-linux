// SPDX-License-Identifier: MPL-2.0

//! Learn which fields a deterministic explanation would need. Each
//! pair of opposite results requires at least one differing field.
//! Grow candidates only when a pair defeats the current grouping.

mod study;
mod validation;

const PROGRAM: u8 = 1;
const TRANSPORT: u8 = 2;
const NAME: u8 = 4;
const ALL: u8 = PROGRAM | TRANSPORT | NAME;

#[derive(Clone, Copy)]
struct Sample {
    context: u8,
    result: bool,
}

fn discover(history: &[Sample], menu: u8) -> Vec<u8> {
    let mut candidates = vec![0];
    for (i, x) in history.iter().enumerate() {
        for y in &history[..i] {
            if x.result == y.result {
                continue;
            }
            let differences = (x.context ^ y.context) & menu;
            if differences == 0 {
                return Vec::new();
            }
            let mut next = Vec::new();
            for fields in candidates {
                if fields & differences != 0 {
                    next.push(fields);
                    continue;
                }
                let mut remaining = differences;
                while remaining != 0 {
                    let field = 1 << remaining.trailing_zeros();
                    next.push(fields | field);
                    remaining ^= field;
                }
            }

            // A strict superset cannot become essential before its
            // subset encounters another pair that it fails to separate.
            next.sort_unstable();
            next.dedup();
            candidates = Vec::new();
            for fields in next {
                if !candidates.iter().any(|&s| s & !fields == 0) {
                    candidates.push(fields);
                }
            }
        }
    }
    candidates
}

// Call only on a consistent grouping. A context that shares no
// observed key gets no forecast, even from the sole remaining rule.
fn forecast(history: &[Sample], fields: u8, context: u8) -> Option<bool> {
    history
        .iter()
        .find(|e| (e.context ^ context) & fields == 0)
        .map(|e| e.result)
}

fn predictions(history: &[Sample], fields: u8) -> String {
    (0..=ALL)
        .map(|context| match forecast(history, fields, context) {
            Some(true) => 'Y',
            Some(false) => 'N',
            None => '?',
        })
        .collect()
}

fn rules(history: &[Sample], candidates: &[u8]) -> String {
    candidates
        .iter()
        .map(|fields| format!("{fields}={}", predictions(history, *fields)))
        .collect::<Vec<_>>()
        .join(",")
}

pub fn compare() {
    study::exercise();
    validation::hold_one_out();
    println!("reports\tmenu\trules\tfull");
    for mut code in 0..3_u32.pow(8) {
        let mut reports = String::new();
        let mut history = Vec::new();
        for context in 0..=ALL {
            let digit = code % 3;
            code /= 3;
            reports.push(['.', 'Y', 'N'][digit as usize]);
            if digit != 0 {
                history.push(Sample {
                    context,
                    result: digit == 1,
                });
            }
        }
        for menu in 0..=ALL {
            let candidates = discover(&history, menu);
            if candidates.is_empty() {
                println!("{reports}\t{menu}\t-\t-");
            } else {
                let simple = rules(&history, &candidates);
                let full = predictions(&history, menu);
                println!("{reports}\t{menu}\t{simple}\t{full}");
            }
        }
    }
}
