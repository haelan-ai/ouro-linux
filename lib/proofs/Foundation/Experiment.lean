-- SPDX-License-Identifier: MPL-2.0

import Foundation.Investigation

/- Can an investigator obtain the missing observation? A test can
   have several replies, including an inconclusive one. The next test
   may depend on the replies so far. -/
namespace Purpose.Experiment

variable {World Report Test Reply Act : Type}

/-- The investigator can repeat a completed test. The world relevant
    to the decision stays fixed. Every listed reply remains possible on
    each call. A test's protection obligation covers interruptions too. -/
structure Protocol (World Test Reply : Type) where
  authorized : World → Test → Prop
  preserves : World → Test → Prop
  responds : World → Test → Reply → Prop

inductive Plan (Test Reply Act : Type) where
  | conclude (a : Act)
  | run (t : Test) (next : Reply → Plan Test Reply Act)

variable (p : Protocol World Test Reply) (meets : World → Act → Prop)

def Ready (w : World) (t : Test) :=
  p.authorized w t ∧ p.preserves w t ∧ ∃ r, p.responds w t r

/-- A branch must work for every possible reply. There is no credit
    for a test with no defined outcome. -/
def Wins (w : World) : Plan Test Reply Act → Prop
  | .conclude a => meets w a
  | .run t next => Ready p w t ∧ ∀ r, p.responds w t r → Wins w (next r)

def Separates (x y : World) (t : Test) :=
  Ready p x t ∧ Ready p y t ∧ ¬∃ r, p.responds x t r ∧ p.responds y t r

/-- Follow a common reply down the tree until the investigator has
    either found a separating test or given the same answer twice. -/
theorem required {x y : World} (apart : ∀ a, meets x a → ¬meets y a)
    (plan : Plan Test Reply Act) (left : Wins p meets x plan) (right : Wins p meets y plan) :
    ∃ t, Separates p x y t := by
  induction plan with
  | conclude a => exact (apart a left right).elim
  | run t next ih =>
    rw [Wins] at left right
    by_cases overlap : ∃ r, p.responds x t r ∧ p.responds y t r
    · obtain ⟨r, hx, hy⟩ := overlap
      exact ih r (left.2 r hx) (right.2 r hy)
    · exact ⟨t, left.1, right.1, overlap⟩

/-- With just two individually solvable possibilities requiring different
    decisions, passive observation or one separating test suffices exactly
    when any terminating adaptive investigation can guarantee success. -/
theorem criterion (see : World → Report) (x y : World)
    (canX : ∃ a, meets x a) (canY : ∃ a, meets y a)
    (apart : ∀ a, meets x a → ¬meets y a) :
    (∃ plan : Report → Plan Test Reply Act,
      Wins p meets x (plan (see x)) ∧ Wins p meets y (plan (see y))) ↔
    see x ≠ see y ∨ ∃ t, Separates p x y t := by
  classical
  constructor
  · rintro ⟨plan, left, right⟩
    by_cases same : see x = see y
    · rw [same] at left
      exact .inr (required p meets apart _ left right)
    · exact .inl same
  · obtain ⟨a, ha⟩ := canX
    obtain ⟨b, hb⟩ := canY
    rintro (different | ⟨t, hx, hy, disjoint⟩)
    · refine ⟨fun r => if r = see y then .conclude b else .conclude a, ?_, ?_⟩
      · simpa only [ite_eq_right different, Wins]
      · simpa only [ite_true, Wins]
    · refine ⟨fun _ => .run t (fun r =>
        if p.responds x t r then .conclude a else .conclude b), ?_, ?_⟩
      · rw [Wins]
        refine ⟨hx, fun r hr => ?_⟩
        simpa only [ite_eq_left hr, Wins]
      · rw [Wins]
        refine ⟨hy, fun r hr => ?_⟩
        have other : ¬p.responds x t r := fun h => disjoint ⟨r,h,hr⟩
        simpa only [ite_eq_right other, Wins]

/-- One particular reply can justify an action even when no strategy
    guarantees receiving that reply. Keep the original possibilities
    that can actually produce it. -/
def Supports (possible : World → Prop) (t : Test) (r : Reply) (a : Act) :=
  (∃ w, possible w ∧ p.responds w t r) ∧
  ∀ w, possible w → p.responds w t r → meets w a

theorem uninformative (possible : World → Prop) (t : Test) (r : Reply)
    (common : ∀ w, possible w → p.responds w t r) (a : Act)
    (justified : Supports p meets possible t r a) :
    ∀ w, possible w → meets w a :=
  fun w h => justified.2 w h (common w h)

end Purpose.Experiment

namespace Purpose.Experiment.Isolation

variable {State Event Protected : Type}

/-- Compare the protected part of the system with a run that omits
    the experiment but carries out the same independent outside edits. -/
theorem anyPrefix (step : State → Event → State) (read : State → Protected)
    (without : Protected → Event → Protected)
    (one : ∀ s e, read (step s e) = without (read s) e)
    (start : State) (events : List Event) :
    read (events.foldl step start) = events.foldl without (read start) := by
  induction events generalizing start with
  | nil => rfl
  | cons e tail ih => simp only [List.foldl_cons, ih, one]

end Purpose.Experiment.Isolation
