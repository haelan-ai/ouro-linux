// SPDX-License-Identifier: MPL-2.0

//! Resolve the same two permissions twice. A gardener can replace an
//! invitation without changing its name or the rights it carries.
use ouro::ring::authority::{Directory, permits};

pub fn compare() {
    println!("case\twaiting\tfresh");
    for case in 0u8..64 {
        let bit = |index: u8| case & (1 << index) != 0;
        let mut active = Directory::default();
        let waiting = [0, 1].map(|user| (user, active.enroll(user, bit(user)).unwrap()));
        let fresh = waiting.map(|(user, credential)| {
            if !bit(user + 2) {
                return (user, credential);
            }
            assert!(active.withdraw(&user, credential));
            (user, active.enroll(user, bit(user + 4)).unwrap())
        });
        let check = |chain| {
            permits(chain, |(user, credential)| {
                active.authenticate(&user, credential) == Some(&true)
            })
        };
        println!("{case}\t{}\t{}", check(waiting), check(fresh));
    }
}
