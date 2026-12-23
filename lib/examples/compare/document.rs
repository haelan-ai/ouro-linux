// SPDX-License-Identifier: MPL-2.0

//! Start with the spelling a person would see in history. Lean starts
//! with an optional name. Compare the resulting storage identities.
use ouro::foundation::record::DocumentId;

pub fn compare() {
    let mut ids = Vec::new();
    for ty in [
        "garden.Valve.v1.configuration",
        "garden.east.Valve.v1.configuration",
    ] {
        assert!(DocumentId::parse(&format!("{ty}/default")).is_none());
        for suffix in ["", "/west", "/east"] {
            let text = format!("{ty}{suffix}");
            let document = DocumentId::parse(&text).unwrap();
            assert_eq!(document.to_string(), text);
            ids.push(document.key());
        }
    }
    println!("left\tright\tcanEditTogether");
    for (i, a) in ids.iter().enumerate() {
        for (j, b) in ids.iter().enumerate() {
            println!("{i}\t{j}\t{}", a != b);
        }
    }
}
