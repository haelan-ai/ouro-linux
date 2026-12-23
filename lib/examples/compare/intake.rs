// SPDX-License-Identifier: MPL-2.0

//! Cross the configuration review with an independent request. The same
//! inputs drive a real Linux store and a separate Lean specification.
use ouro::engine::admission::Review;
use ouro::engine::request::{Reply, Request, Stage};

pub fn compare() {
    println!("mask\tinstalled\tanswer\tdelegates");
    for mask in 0..2048u32 {
        let bit = |n: u32| mask & (1 << n) != 0;
        // Two decisions, with an optional duplicate, missing verdict or
        // replaced owner. Count the settings that would actually land.
        let mut keys = vec![0, 1];
        if bit(4) {
            keys.push(0);
        }
        let installed = Review::open(keys.into_iter().map(|key| (key, ())), 1)
            .ok()
            .and_then(|review| {
                let current = if bit(2) { 2 } else { 1 };
                review
                    .finish(&current, |&k, _| {
                        (bit(k) && (k == 0 || !bit(3))).then_some(()).ok_or(())
                    })
                    .ok()
            })
            .map_or(0, |plan| plan.into_changes().len());

        // The host can observe a late rewrite even after work has ended.
        // It cannot use that rewrite to grant authority a second time.
        let mut reservation = Request::reserve(&0, 1, "inspector", 1, 10, true).unwrap();
        let reply = match (bit(6), bit(5)) {
            (false, false) => None,
            (false, true) => Some(Reply::Running),
            (true, false) => Some(Reply::Done),
            (true, true) => Some(Reply::Failed),
        };
        if reply.is_some() {
            reservation.observe(&1, true, true, reply);
        }
        if bit(10) {
            reservation.observe(&1, true, true, Some(Reply::Acknowledged));
        }
        if bit(9) {
            reservation.observe(&1, true, true, Some(Reply::Running));
        }
        let current = reservation.current(&"inspector", if bit(7) { 2 } else { 1 });
        let now = if bit(8) { 10 } else { 9 };
        let answer = match reservation.stage(&now, current) {
            Stage::Waiting => "waiting",
            Stage::Closed | Stage::Expired => "unavailable",
            Stage::Reported(Reply::Running) => "running",
            Stage::Reported(Reply::Acknowledged) => "acknowledged",
            Stage::Reported(Reply::Done) => "done",
            Stage::Reported(Reply::Failed) => "failed",
        };
        let grant = reservation.delegates(&now, current, true, true);
        println!("{mask}\t{installed}\t{answer}\t{grant}");
    }
}
