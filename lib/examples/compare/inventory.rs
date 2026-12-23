// SPDX-License-Identifier: MPL-2.0

//! Compare release admission and the rights of the first user with Lean.
//! Our tiny host encodes each declaration as a user and two flags.
//! The Linux comparison uses a directory of full program declarations.
use ouro::ring::authority::inventory::{Inventory, digest};

pub fn compare() {
    println!("case\tadmitted\tread\tdelegate");
    for case in 0u8..128 {
        let fault = case % 8;
        let a = ("meter".to_owned(), vec![1, (case >> 3) & 3]);
        let mut b = (
            "display".to_owned(),
            vec![if fault == 7 { 2 } else { 1 }, case >> 5],
        );
        if fault == 4 {
            b.1.clear();
        }
        let mut approved = vec![(a.0.clone(), digest(&a.1)), (b.0.clone(), digest(&b.1))];
        let mut files = vec![b, a];
        match fault {
            1 => {
                files.remove(0);
            }
            2 => files[0].1[1] ^= 1,
            3 => files.push(("standby".into(), vec![1, 0])),
            5 => approved.push(approved[0].clone()),
            6 => files.clear(),
            _ => {}
        }

        let inventory = Inventory::check(approved, files, |_, bytes| match *bytes {
            [user, flags @ 0..=3] => Ok((user, flags)),
            _ => Err("expected a user and two flags".to_owned()),
        });
        let holds = |right: u8| {
            inventory.as_ref().is_ok_and(|plan| {
                plan.entries()
                    .iter()
                    .any(|&(user, rights)| user == 1 && rights & right != 0)
            })
        };
        println!("{case}\t{}\t{}\t{}", inventory.is_ok(), holds(1), holds(2));
    }
}
