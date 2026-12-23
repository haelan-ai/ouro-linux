// SPDX-License-Identifier: MPL-2.0

//! Each accepted application contributes one digit to the sequence.
//! Compare order and identity even when the final retry fails.
use ouro::engine::publication::Publications;

pub fn compare() {
    println!("case\tadmitted\tvisible\twaiting");
    for case in 0u8..64 {
        let bit = |index: u8| case & (1 << index) != 0;
        let mut stream = Publications::default();
        let mut admitted = 0;
        let mut visible = 0;
        let mut deliver = |stream: &mut Publications<u64>, ok: bool| {
            stream
                .publish(|number, &entry| {
                    if !ok {
                        return Err(());
                    }
                    assert_eq!(number, entry);
                    visible = visible * 10 + entry;
                    Ok(())
                })
                .is_ok()
        };
        for (index, accept, available) in [(1, bit(0), bit(1)), (2, bit(3), bit(4))] {
            if index == 2 && !deliver(&mut stream, bit(2)) {
                assert!(stream.begin().is_err());
                break;
            }
            let turn = stream.begin().unwrap();
            assert_eq!(turn.number(), index);
            if accept {
                admitted = admitted * 10 + index;
                deliver(turn.record(index, ()), available);
            }
        }
        let waiting = !deliver(&mut stream, bit(5));
        println!("{case}\t{admitted}\t{visible}\t{waiting}");
    }
}
