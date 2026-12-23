-- SPDX-License-Identifier: MPL-2.0

import Foundation.Purpose
import Ring.Independence

/- Reuse the six checks, the controller and its actual write list.
   Here the scalar is a selector setting (1 left, 2 right). The two
   installations differ only in the hoses beyond that selector. -/
namespace Purpose.Irrigation
open Independence Side Water

inductive Hoses where
  | straight | crossed

def issue (valve : Side) : Run :=
  reference (writer 2) (sample (if valve = left then 1 else 2))

-- A single setting releases a dose into the connected hose.
def receive (h : Hoses) (run : Run) : Option Side :=
  match run.writes with
  | [1] => some (match h with | .straight => left | .crossed => right)
  | [2] => some (match h with | .straight => right | .crossed => left)
  | _ => none

def watered (h : Hoses) (a : Side) : Bool :=
  decide (receive h (issue a) = some left)

/-- The dry tray is on the left. Even the complete intake history
    (including its causes and image measurements) is the same. -/
theorem governedFailure :
    (∀ rule, Keeps reference rule) ∧
    (issue left).answer = .accepted ∧ (issue left).writes = [1] ∧
    watered .straight left = true ∧ watered .crossed left = false :=
  ⟨correct, by decide, by decide, by decide, by decide⟩

/-- No decision procedure using a shared observation can always
    direct the water correctly. Both installations are serviceable. -/
theorem before {R : Type} (see : Hoses → R) :
    Can see (fun h a => watered h a = true) ↔ see .straight ≠ see .crossed := by
  constructor
  · rintro ⟨choose, ok⟩ same
    have x := ok .straight
    rw [same] at x
    have y := ok .crossed
    cases e : choose (see .crossed) with
    | left => rw [e] at y; exact absurd y (by decide)
    | right => rw [e] at x; exact absurd x (by decide)
  · intro distinct
    classical
    refine ⟨fun r => if r = see .straight then left else right, ?_⟩
    intro h
    cases h
    · simp
      decide
    · simp [Ne.symm distinct]
      decide

/-- Even a perfect verifier of the write cannot certify this purpose
    if both installations look alike after the command. -/
theorem afterCommand {R : Type} (see : Hoses → R) :
    Can see (fun h verdict => verdict = watered h left) ↔
    see .straight ≠ see .crossed := by
  rw [exactAnswer]
  constructor
  · exact fun fine same => absurd (fine .straight .crossed same) (by decide)
  · intro distinct x y eq
    cases x <;> cases y
    · rfl
    · exact absurd eq distinct
    · exact absurd eq distinct.symm
    · rfl

theorem ledgerInsufficient :
    ¬ Can (fun _ : Hoses => issue left) (fun h verdict => verdict = watered h left) :=
  fun can => (afterCommand _).mp can rfl

theorem receiptSuffices :
    Can (fun h => receive h (issue left)) (fun h verdict => verdict = watered h left) :=
  (afterCommand _).mpr (by decide)

-- The model predicts straight hoses. Its guaranteed choice is wrong
-- on the crossed installation. Include both layouts and no single
-- valve carries a guarantee, even with every grant.
def assumed : Task := ⟨left, straight, .dry, fun _ => true⟩
def uncertain : Task := { assumed with outcomes := fun a =>
  [receive .straight (issue a), receive .crossed (issue a)] }

theorem incompletePrediction :
    pick (options assumed) = some left ∧
    receive .crossed (issue left) ∉ assumed.outcomes left ∧
    watered .crossed left = false ∧ pick (options uncertain) = none := by decide

end Purpose.Irrigation
