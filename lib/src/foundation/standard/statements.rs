// SPDX-License-Identifier: MPL-2.0

//! Independent roots let a library refine a statement without claiming
//! that its contents have been verified as a fact.
use super::super::Category::Nature;

crate::library! { pub STATEMENTS in "foundation" {
    OBSERVATION: "observation", 1, Nature, "What a source reports observing. The source can be mistaken.", [];
    ASSERTION: "assertion", 1, Nature, "What a participant says is so. Authorship alone cannot establish its truth.", [];
    HYPOTHESIS: "hypothesis", 1, Nature, "A possible explanation that an observation could challenge.", [];
}}
