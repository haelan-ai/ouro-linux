// SPDX-License-Identifier: MPL-2.0

use ouro::engine::upgrade::lifecycle::{Attempt, Decision, Phase, Work, decide};

pub fn compare() {
    println!("case\tchange\ttransition\tbulk\tessential\tsend\tdecision");
    for i in 0..36 {
        let phase = [Phase::Serving, Phase::Preparing, Phase::Quiescing][i % 3];
        let answer = [Ok(None), Ok(Some(7)), Err(())][i / 3 % 3];
        let mut attempt = Attempt::default();
        if i >= 18 {
            let _ = attempt.submit(|| ());
        }
        let send = attempt.submit(|| ()).is_some();
        let decision = match decide(answer, i / 9 % 2 == 1) {
            Decision::Observe => "observe".to_owned(),
            Decision::Confirmed(id) => id.to_string(),
            Decision::Rejected(()) => "rejected".to_owned(),
            Decision::Unconfirmed => "unconfirmed".to_owned(),
        };
        println!(
            "{i}\t{}\t{}\t{}\t{}\t{send}\t{decision}",
            phase.admits(Work::Change),
            phase.admits(Work::Transition),
            phase.admits(Work::BulkRead),
            phase.admits(Work::Essential)
        );
    }
}
