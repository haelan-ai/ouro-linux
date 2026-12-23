// SPDX-License-Identifier: MPL-2.0

use ouro::foundation::investigation::projection::{Addition, Prediction, changes_value, project};

#[test]
fn a_different_winner_can_still_use_the_blocked_pipe() {
    for rank in 0..=u8::MAX {
        let current = Some((rank, "blocked"));
        let changes = |addition| {
            let prediction = project(&current, &addition);
            changes_value(&&"blocked", &prediction)
        };
        assert_eq!(changes(Addition::Unknown), None);
        assert_eq!(changes(Addition::Outside), Some(false));
        for proposed in 0..=u8::MAX {
            for pipe in ["blocked", "other"] {
                let result = changes(Addition::Ranked(proposed, pipe));
                assert_eq!(result.is_none(), rank == proposed);
                assert_eq!(result == Some(true), proposed > rank && pipe != "blocked");
            }
        }
    }
}

#[test]
fn every_priority_pair_preserves_its_inputs_and_names_the_winner() {
    for rank in 0..=u8::MAX {
        let current = Some((rank, "existing"));
        assert_eq!(project(&current, &Addition::Unknown), Prediction::Unknown);
        assert_eq!(
            project(&current, &Addition::Outside),
            Prediction::Retained(&"existing")
        );
        for proposed in 0..=u8::MAX {
            let addition = Addition::Ranked(proposed, "new");
            let result = project(&current, &addition);
            assert_eq!(project(&None, &addition), Prediction::Unknown);
            match result {
                Prediction::Added(value) => {
                    assert!(proposed > rank);
                    assert_eq!(*value, "new");
                }
                Prediction::Retained(value) => {
                    assert!(proposed < rank);
                    assert_eq!(*value, "existing");
                }
                Prediction::Tie => assert_eq!(proposed, rank),
                Prediction::Unknown => panic!("both ranks were known"),
            }
            assert_eq!(current, Some((rank, "existing")));
            assert_eq!(addition, Addition::Ranked(proposed, "new"));
        }
    }
}
