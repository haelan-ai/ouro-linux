// SPDX-License-Identifier: MPL-2.0

//! The same note can be public or private. The source is a separate
//! reference, and a reader can be permitted to see one without the other.
use ouro::ring::disclosure::{Difference, Disclosure};

#[derive(PartialEq)]
struct View {
    value: Option<u8>,
    link: bool,
    revision: u8,
}

fn columns(view: Option<&View>) -> String {
    match view {
        None => "0\tfalse\t0".into(),
        Some(v) => format!("{}\t{}\t{}", v.value.unwrap_or(0), v.link, v.revision),
    }
}

pub fn compare() {
    println!("mask\tbefore\tlink\trevision\tafter\tlink\trevision\tnotice");
    for mask in 0_u16..1024 {
        let bit = |i: u32| mask & (1 << i) != 0;
        let observe = |present: bool, read: bool, target, value, revision| {
            let access = Disclosure::new(read, read, read);
            (present && access.inspects()).then(|| View {
                value: access.field(bit(2), false).then_some(value),
                link: access.link(target, true),
                revision: if access.tracks() { revision } else { 0 },
            })
        };
        let a = observe(bit(6), bit(0), bit(3), 1, 1);
        let b = observe(
            bit(7),
            bit(1) && !bit(9),
            bit(4),
            1 + u8::from(bit(5)),
            1 + u8::from(bit(8)),
        );
        let before = columns(a.as_ref());
        let after = columns(b.as_ref());
        let notice = match Difference::between(a.as_ref(), b) {
            None => "quiet",
            Some(Difference::Lost) => "lost",
            Some(Difference::Appeared(_)) => "appeared",
            Some(Difference::Changed(_)) => "changed",
        };
        println!("{mask}\t{before}\t{after}\t{notice}");
    }
}
