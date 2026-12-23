// SPDX-License-Identifier: MPL-2.0

//! Vary what the caller learns independently of what the owner did.
//! Count dispatches at the sender, including those with no reply.
use ouro::client::submission::{Decision, Failure, Verdict, observe, submit};
use ouro::{Address, Reply, RequestStage as Stage};

pub fn compare() {
    let ty = "garden.Vent.v1.check";
    println!("mask\tsends\tdecision\tstage");
    for mask in 0..1024 {
        let code = mask & 7;
        let mut sends = 0;
        let answer = submit((code != 0).then_some(code).ok_or(()), |code| {
            sends += 1;
            if matches!(code, 1 | 2) {
                // The caller hears exactly the same thing in both cases.
                return Err(());
            }
            let rows = if matches!(code, 4 | 6 | 7) {
                vec![Verdict {
                    document: format!("{ty}/1"),
                    rejection: (code != 6).then(|| "denied".into()),
                }]
            } else {
                vec![]
            };
            Decision::reported(code >= 5, mask & 512 != 0, rows).ok_or(())
        });
        let decision = match &answer {
            Err(Failure::NotSent(_)) => "not-sent",
            Err(Failure::Unknown(_)) => "unknown",
            Ok(Decision::Refused(_)) => "refused",
            Ok(Decision::Accepted(_)) => "accepted",
            Ok(Decision::AwaitingPublication(_)) => "pending",
        };
        let actual = Address::new(
            if mask & 8 != 0 {
                ty
            } else {
                "garden.Pump.v1.check"
            },
            "1",
        );
        let stage = [
            None,
            Some(Stage::Waiting),
            Some(Stage::Reported(Reply::Running)),
            Some(Stage::Reported(Reply::Acknowledged)),
            Some(Stage::Reported(Reply::Done)),
            Some(Stage::Reported(Reply::Failed)),
            Some(Stage::Closed),
            Some(Stage::Expired),
        ][mask >> 6 & 7];
        let seen = answer.ok().and_then(|answer| {
            let key = Address::new(ty, answer.request_id(ty)?);
            observe(&key, &actual, mask & 16 != 0, mask & 32 != 0, stage)
        });
        println!(
            "{mask}\t{sends}\t{decision}\t{}",
            seen.map_or("-", Stage::label)
        );
    }
}
