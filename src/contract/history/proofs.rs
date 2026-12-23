// SPDX-License-Identifier: MPL-2.0

//! Proofs of the history's chain, for Kani (`cargo kani -Z stubbing`).
//! Each harness states one property; Kani checks it for every input up
//! to the bounds it names, and checks no input in them panics.
//!
//! The chain's proofs don't trust SHA-256 to be anything but a function:
//! `oracle` stands in for it, answering each new input with any value
//! at all and the same input with the same value, so a proof holds for
//! every function SHA-256 could be. What they prove is that the only way
//! two different histories can reach the same value is a hash collision
//! (two inputs, one output) or a hash that lands back on the anchor.

use super::*;

/// The most inputs one harness hashes.
const ASKED: usize = 8;

static mut INPUTS: [[u8; 64]; ASKED] = [[0; 64]; ASKED];
static mut OUTPUTS: [[u8; 32]; ASKED] = [[0; 32]; ASKED];
static mut COUNT: usize = 0;

/// SHA-256 as any function at all: a new input gets any value, an input
/// asked before the value it got. Only 64-byte inputs, an extend's.
fn oracle(bytes: &[u8]) -> [u8; 32] {
    assert!(
        bytes.len() == 64,
        "the chain hashes only a value and a change"
    );
    let input: [u8; 64] = bytes.try_into().unwrap();
    // SAFETY: Kani runs one harness on one thread.
    unsafe {
        let count = COUNT;
        for i in 0..ASKED {
            if i < count && INPUTS[i] == input {
                return OUTPUTS[i];
            }
        }
        assert!(count < ASKED, "the harness asked more than ASKED hashes");
        let output: [u8; 32] = kani::any();
        INPUTS[count] = input;
        OUTPUTS[count] = output;
        COUNT = count + 1;
        output
    }
}

/// Whether the oracle gave two different inputs one output.
fn collided() -> bool {
    // SAFETY: as in `oracle`.
    unsafe {
        let count = COUNT;
        for i in 0..ASKED {
            for j in 0..ASKED {
                if i < j && j < count && OUTPUTS[i] == OUTPUTS[j] && INPUTS[i] != INPUTS[j] {
                    return true;
                }
            }
        }
        false
    }
}

/// Whether some input hashed to `value`.
fn landed_on(value: [u8; 32]) -> bool {
    // SAFETY: as in `oracle`.
    unsafe {
        let count = COUNT;
        (0..ASKED).any(|i| i < count && OUTPUTS[i] == value)
    }
}

/// The longest history a chain harness replays.
const LONGEST: usize = 3;

/// Any history of up to `N` changes: their hashes and how many.
fn any_history<const N: usize>() -> ([Hash; N], usize) {
    let length: usize = kani::any();
    kani::assume(length <= N);
    (core::array::from_fn(|_| Hash(kani::any())), length)
}

/// The value after replaying `changes` onto `anchor`, as the node's chain
/// (`Chain::add`) and the CLI's proof (`trust::prove`) do: each change's
/// hash extended in turn.
fn replay(anchor: [u8; 32], changes: &[Hash]) -> [u8; 32] {
    changes.iter().fold(anchor, extend)
}

/// Property 1, one step: one extend's value says both what it extended
/// and what with, unless SHA-256 collided. Every longer replay follows
/// from it, step by step back from the newest: two histories reach one
/// value only if their newest changes are one and so are the values
/// before them, back to where the shorter one's anchor is the longer
/// one's value, a cut, as when the oldest segments were dropped. The
/// harness after it checks that for short histories from one anchor.
#[kani::proof]
#[kani::stub(crate::sha256::sha256, oracle)]
#[kani::unwind(66)]
fn one_extend_is_exact() {
    let (a, b): ([u8; 32], [u8; 32]) = (kani::any(), kani::any());
    let (x, y) = (Hash(kani::any()), Hash(kani::any()));
    if extend(a, &x) == extend(b, &y) && !collided() {
        assert!(a == b && x == y);
    }
}

/// Property 1, from one anchor: two histories that differ in any way (a
/// change altered, added, dropped or moved) replay to different values,
/// unless SHA-256 collided or came back to the anchor.
#[kani::proof]
#[kani::stub(crate::sha256::sha256, oracle)]
#[kani::unwind(66)]
fn replay_from_one_anchor_is_exact() {
    let anchor: [u8; 32] = kani::any();
    let (a, a_length) = any_history::<LONGEST>();
    let (b, b_length) = any_history::<LONGEST>();
    let (a, b) = (&a[..a_length], &b[..b_length]);
    if a != b && replay(anchor, a) == replay(anchor, b) {
        assert!(collided() || landed_on(anchor));
    }
}
