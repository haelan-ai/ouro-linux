-- SPDX-License-Identifier: MPL-2.0

import Meaning

namespace Replay.Proposal
open Meaning
def candidate : Rule := ⟨"sunflowers.v1", ⟨"level", "gauge"⟩, "low", .byContext ⟨"position", "stand"⟩ [("stationary", "refill"), ("moving", "refill")], "adequate", 20⟩
def signedRule : Rule := ⟨"sunflowers.v1", ⟨"level", "gauge"⟩, "low", .byContext ⟨"position", "stand"⟩ [("stationary", "refill"), ("moving", "warn")], "adequate", 20⟩
-- changed-branch
theorem changed_branch : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "vase", "moving", 10⟩), (some ⟨signedRule, "caretaker", "vase", ["refill", "warn"]⟩)⟩
          decideRequest candidate i = none ∧ judge candidate i none none = .unknown := by decide +kernel
-- unchanged-branch
theorem unchanged_branch : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "vase", "stationary", 10⟩), (some ⟨signedRule, "caretaker", "vase", ["refill", "warn"]⟩)⟩
          decideRequest candidate i = none ∧ judge candidate i none none = .unknown := by decide +kernel
end Replay.Proposal
