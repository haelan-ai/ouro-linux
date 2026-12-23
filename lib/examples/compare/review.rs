// SPDX-License-Identifier: MPL-2.0

//! Two owners review settings while the world can change around them.
//! Use the same events as Cases/Review.lean and the store's review test.
use ouro::engine::admission::Review;

pub fn compare() {
    println!("case\tinstalled");
    for case in 0u8..64 {
        let bit = |index: u8| case & (1 << index) != 0;
        let order = if bit(2) { [1, 0] } else { [0, 1] };
        let settings = order.map(|owner| (owner, 10 * (owner + 1)));
        let review = Review::open(settings.into_iter().enumerate(), 1).unwrap();
        let mut published = [0, 1].map(|key| *review.candidate(&key).unwrap());
        let mut votes = published.map(|(owner, _)| (1, bit(owner)));
        let observed = votes;
        if bit(3) {
            published.swap(0, 1);
        }
        if bit(5) {
            votes[0] = (2, false);
        }
        let current = if bit(4) { 2 } else { 1 };
        let decision = review.finish(&current, |&position, &candidate| {
            (published[position] == candidate
                && votes[position] == observed[position]
                && votes[position].1)
                .then_some(())
                .ok_or(())
        });
        let installed = decision.is_ok();
        if let Ok(batch) = decision {
            assert!(
                batch
                    .into_changes()
                    .into_iter()
                    .eq(settings.into_iter().enumerate())
            );
        }
        println!("{case}\t{installed}");
    }
}
