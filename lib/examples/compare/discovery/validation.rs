// SPDX-License-Identifier: MPL-2.0

//! Try every assignment of outcomes to the eight contexts. The learner
//! gets seven examples. Only the scorer gets the missing answer.

use super::{ALL, NAME, PROGRAM, Sample, TRANSPORT, discover, forecast};

fn predict(history: &[Sample], missing: u8) -> Option<bool> {
    let candidates = discover(history, ALL);
    let first = forecast(history, candidates[0], missing);
    // With exactly one corner missing, all minimal groupings agree.
    for &fields in &candidates[1..] {
        assert_eq!(forecast(history, fields, missing), first);
    }
    first
}

pub(super) fn hold_one_out() {
    let mut scores = [[0; 3]; 4];
    for world in 0..=u8::MAX {
        let actual = |context: u8| world & (1 << context) != 0;
        let needed = [PROGRAM, TRANSPORT, NAME]
            .into_iter()
            .filter(|&field| (0..=ALL).any(|x| actual(x) != actual(x ^ field)))
            .count();
        for missing in 0..=ALL {
            let history: Vec<_> = (0..=ALL)
                .filter(|&x| x != missing)
                .map(|context| Sample {
                    context,
                    result: actual(context),
                })
                .collect();
            let column = match predict(&history, missing) {
                Some(value) if value == actual(missing) => 0,
                Some(_) => 1,
                None => 2,
            };
            scores[needed][column] += 1;
        }
    }

    // Rows count indispensable fields. Columns count correct forecasts,
    // incorrect forecasts and abstentions, in that order.
    assert_eq!(
        scores,
        [[16, 0, 0], [48, 0, 0], [240, 0, 0], [0, 304, 1440]]
    );
}
