// SPDX-License-Identifier: MPL-2.0

//! The route can change independently of the identity of the greenhouse.
//! Vary the session and evidence separately to detect a stale binding.
use ouro::client::{connection::Connection, submission::observe};
use ouro::{Reply, RequestStage};

pub fn compare() {
    let peer = (1, 1);
    let original = Connection::verify(&peer, &1, Some((&peer, &1))).unwrap();
    let receipt = original.bind(1, (1, 1));
    println!("mask\tconnected\tcontinuous\tvisible");
    for mask in 0u16..512 {
        let bit = |n: u32| mask & (1u16 << n) != 0;
        // Bit zero varies the route. The checker has no route argument.
        let shown = if bit(1) {
            peer
        } else if bit(2) {
            (2, 1)
        } else {
            (1, 2)
        };
        let current = if bit(2) { 1 } else { 2 };
        let checked = if bit(3) { current } else { 1 };
        let evidence = (!bit(8)).then_some((&shown, &checked));
        let link = Connection::verify(receipt.peer(), &current, evidence);
        let engine = if bit(4) { 1 } else { 2 };
        let work = if bit(5) {
            (1, 1)
        } else if bit(3) {
            (1, 2)
        } else {
            (2, 1)
        };
        let same = link
            .as_ref()
            .is_some_and(|c| c.continues(&receipt, &engine, &work));
        let seen = observe(
            receipt.work(),
            &work,
            bit(6),
            bit(7),
            same.then_some(RequestStage::Reported(Reply::Done)),
        );
        println!(
            "{mask}\t{}\t{}\t{}",
            u8::from(link.is_some()),
            u8::from(same),
            u8::from(seen.is_some())
        );
    }
}
