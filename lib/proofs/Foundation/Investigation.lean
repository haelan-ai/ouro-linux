-- SPDX-License-Identifier: MPL-2.0

import Foundation.Purpose

/- A question can disclose an owner's existing intent. It cannot give
   permission to act, change that intent or create a working path. -/
namespace Purpose.Investigation

variable {World Report Reply Act : Type}

/-- A recommendation justified by the report must work in every
    situation that could have produced it. -/
def Safe (see : World → Report) (meets : World → Act → Prop) (r : Report) (a : Act) :=
  ∀ w, see w = r → meets w a

inductive Choice (Reply Act : Type) where
  | recommend (a : Act)
  | ask (after : Reply → Act)

def Choice.run (c : Choice Reply Act) (reply : Reply) : Act :=
  match c with
  | .recommend a => a
  | .ask next => next reply

def Choice.asks : Choice Reply Act → Prop
  | .recommend _ => False
  | .ask _ => True

def Works (see : World → Report) (reply : World → Reply)
    (meets : World → Act → Prop) (plan : Report → Choice Reply Act) :=
  ∀ w, meets w ((plan (see w)).run (reply w))

variable {see : World → Report} {reply : World → Reply} {meets : World → Act → Prop}

/-- Every successful plan must ask on a report with no common action. -/
theorem necessary {plan : Report → Choice Reply Act} (ok : Works see reply meets plan)
    {r : Report} (uncertain : ¬∃ a, Safe see meets r a) : (plan r).asks := by
  cases h : plan r with
  | ask => trivial
  | recommend a =>
    refine (uncertain ⟨a, ?_⟩).elim
    intro w same
    simpa [same, h, Choice.run] using ok w

/-- Whenever knowing the answer would suffice, a single plan can succeed
    and ask on exactly the reports on which every successful plan must ask.
    The answer is available only in the continuation of an actual question. -/
theorem selective (see : World → Report) (reply : World → Reply)
    (meets : World → Act → Prop) :
    Can (fun w => (see w, reply w)) meets ↔
    ∃ plan, Works see reply meets plan ∧
      ∀ r, (plan r).asks ↔ ¬∃ a, Safe see meets r a := by
  classical
  constructor
  · rintro ⟨choose, ok⟩
    let plan := fun r => if h : ∃ a, Safe see meets r a then
        Choice.recommend h.choose else Choice.ask (fun q => choose (r,q))
    refine ⟨plan, ?_, ?_⟩
    · intro w
      unfold plan
      split
      · next h => exact h.choose_spec w rfl
      · exact ok w
    · intro r
      unfold plan
      split <;> simp_all only [Choice.asks, not_true_eq_false, not_false_eq_true]
  · rintro ⟨plan, works, _⟩
    exact ⟨fun p => (plan p.1).run p.2, works⟩

/-- If silence is possible in every world, a guarantee even on silence
    already supplies a policy that never asks. -/
theorem silence (see : World → Report) (meets : World → Act → Prop)
    (reply : World → Reply) :
    (∃ choose : Report → Option Reply → Act,
      ∀ w, meets w (choose (see w) none) ∧ meets w (choose (see w) (some (reply w)))) ↔
    Can see meets := by
  constructor
  · rintro ⟨choose, ok⟩
    exact ⟨fun r => choose r none, fun w => (ok w).1⟩
  · rintro ⟨choose, ok⟩
    exact ⟨fun r _ => choose r, fun w => ⟨ok w, ok w⟩⟩

/-- No amount of computation on identical observations can overcome this
    witness, even if the choice of which observation to read next varies. -/
theorem indistinguishable {x y : World} (same : see x = see y)
    (apart : ∀ a, meets x a → ¬meets y a) : ¬Can see meets := by
  rintro ⟨choose, ok⟩
  have left := ok x
  rw [same] at left
  exact apart _ left (ok y)

/-- An impossible objective remains impossible under perfect disclosure. -/
theorem impossible {x : World} (noneWork : ∀ a, ¬meets x a) (observe : World → Report) :
    ¬Can observe meets := by
  rintro ⟨choose, ok⟩
  exact noneWork _ (ok x)

/-- Extra observations cannot invalidate an existing strategy. -/
theorem more [Nonempty Act] {fine : World → Reply} (refines : Refines fine see) (ok : Can see meets) :
    Can fine meets := by
  rw [common] at ok ⊢
  intro s
  by_cases present : ∃ w, fine w = s
  · obtain ⟨w, hw⟩ := present
    obtain ⟨a, pass⟩ := ok (see w)
    exact ⟨a, fun v hv => pass v (refines v w (hv.trans hw.symm))⟩
  · -- Total policies still need a default for an unused input.
    exact ⟨Classical.ofNonempty, fun v hv => (present ⟨v, hv⟩).elim⟩

/-- A two-world test eliminates the unknown decision procedure. If the
    reports coincide, a single recommendation must satisfy both sides. -/
def pair (x y : World) : Bool → World
  | false => x
  | true => y

theorem two (x y : World) (see : World → Report) (meets : World → Act → Prop) :
    Can (fun b => see (pair x y b)) (fun b => meets (pair x y b)) ↔
    ∃ a b, meets x a ∧ meets y b ∧ (see x = see y → a = b) := by
  classical
  constructor
  · rintro ⟨choose, ok⟩
    exact ⟨_, _, ok false, ok true, fun h => congrArg choose h⟩
  · rintro ⟨a, b, left, right, consistent⟩
    refine ⟨fun r => if r = see y then b else a, ?_⟩
    intro i
    cases i
    · change meets x (if see x = see y then b else a)
      split
      · next h => rwa [← consistent h]
      · exact left
    · simpa [pair] using right

end Purpose.Investigation
