// SPDX-License-Identifier: MPL-2.0

//! Exercise the public protocol without a file, network or signing key.
//! The Linux comparison separately feeds the same variations to its
//! result parser and follower. A case number encodes twelve variations.
use ouro::engine::upgrade::{Expected, Selection, Trial};

pub fn compare() {
    println!("case\tstaged\tcommitted\tpinned");
    for i in 0..4096u16 {
        let bit = |n: u32| i & (1 << n) != 0;
        let field = |n| if bit(n) { "other" } else { "chosen" };
        let observed = Selection::new(field(0), field(1), field(2), "chosen").unwrap();
        let stage = Expected::new("chosen", "chosen", "chosen").staged("chosen", observed);
        let staged = stage.is_some();
        let result = Selection::new(field(5), field(6), field(7), field(8)).unwrap();
        let trial = if bit(9) {
            Trial::RolledBack
        } else {
            Trial::Committed
        };
        let done = stage.and_then(|s| {
            s.admit("chosen")
                .finish(&field(3), &field(4), &result, trial)
        });
        let committed = done.is_some();
        let pinned = !bit(10) && done.and_then(|d| d.confirm(&"chosen", field(11))).is_some();
        println!("{i}\t{staged}\t{committed}\t{pinned}");
    }
}
