-- SPDX-License-Identifier: MPL-2.0
import Projection

open Aeneas Aeneas.Std projection

namespace Counterfactual

variable {T : Type} (basis : Option (U8 × T)) (change : Addition T)
  (a b : U8) (x y : T)

theorem missing : project none change = .ok .Unknown := by
  rfl

theorem incomplete : project basis .Unknown = .ok .Unknown := by
  rcases basis with _ | ⟨_, _⟩ <;> rfl

theorem outside : project (some (a, x)) .Outside = .ok (.Retained x) := by
  rfl

theorem higher (h : b > a) :
    project (some (a, x)) (.Ranked b y) = .ok (.Added y) := by
  have gt : a.val < b.val := h
  simp [project, gt]

theorem lower (h : b < a) :
    project (some (a, x)) (.Ranked b y) = .ok (.Retained x) := by
  have lt : b.val < a.val := h
  simp [project, lt, Nat.le_of_lt lt]

theorem tied :
    project (some (a, x)) (.Ranked a y) = .ok .Tie := by
  simp [project]

-- Even when both inputs carry the same value the constructor records
-- which input would win. The projection cannot invent a third value.
theorem provenance :
    ∃ answer, project basis change = .ok answer ∧
      (∀ v, answer = .Added v → ∃ rank, change = .Ranked rank v) ∧
      (∀ v, answer = .Retained v → ∃ rank, basis = some (rank, v)) := by
  rcases basis with _ | ⟨a, x⟩
  · exact ⟨.Unknown, rfl, by simp, by simp⟩
  cases change with
  | Unknown => exact ⟨.Unknown, rfl, by simp, by simp⟩
  | Outside => exact ⟨.Retained x, rfl, by simp, by simp⟩
  | Ranked b y =>
    rcases lt_trichotomy a b with h | h | h
    · exact ⟨.Added y, higher a b x y h, by simp, by simp⟩
    · subst b
      exact ⟨.Tie, tied a x y, by simp, by simp⟩
    · exact ⟨.Retained x, lower a b x y h, by simp, by simp⟩

-- If the same inputs admit two different outcomes, no classifier of
-- the prediction alone can correctly certify recovery in both worlds.
theorem cannotCertify {World : Type} (recovered : World → Bool)
    (consistent : World → Prop) (yes no : World)
    (hy : consistent yes) (hn : consistent no) (diff : recovered yes ≠ recovered no)
    (claim : Prediction T → Bool) :
    ∃ answer, project basis change = .ok answer ∧
      ∃ world, consistent world ∧ claim answer ≠ recovered world := by
  obtain ⟨answer, run, _⟩ := provenance basis change
  refine ⟨answer, run, ?_⟩
  by_cases h : claim answer = recovered yes
  · exact ⟨no, hn, h.symm ▸ diff⟩
  · exact ⟨yes, hy, h⟩

variable (eq : core.cmp.Eq T)

-- Only the supplied inequality on the two values is assumed.
theorem changesExactly [DecidableEq T]
    (law : eq.partialEqInst.ne y x = .ok (decide (y ≠ x))) :
    (project (some (a, x)) (.Ranked b y) >>= changes_value eq x) = .ok (some true)
      ↔ a < b ∧ y ≠ x := by
  rcases lt_trichotomy a b with h | h | h
  · rw [higher a b x y h]
    simp [changes_value, core.cmp.impls.PartialEqShared.ne, law, h]
  · subst b
    rw [tied]
    simp [changes_value]
  · rw [lower a b x y h]
    simp [changes_value, not_lt_of_ge (le_of_lt h)]

-- Includes both losing and tied additions. Neither justifies promising
-- a different selection under the fixed-entry, strict-ranking assumption.
theorem noHigher (valid : b ≤ a) :
    (project (some (a, x)) (.Ranked b y) >>= changes_value eq x) ≠ .ok (some true) := by
  rcases lt_or_eq_of_le valid with h | h
  · rw [lower a b x y h]
    simp [changes_value]
  · subst b
    rw [tied]
    simp [changes_value]

end Counterfactual
