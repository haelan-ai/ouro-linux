-- SPDX-License-Identifier: MPL-2.0

import Revision

/-! ## Piece 24. Different needs, one allowance

An observation can put a bound on a hidden requirement. A shared
balance can bound the joint cost of acting on several such observations.
The two claims have different assumptions. -/

namespace Allocation

abbrev Pair := Nat × Nat

def meets (budget : Nat) (need plan : Pair) : Prop :=
  plan.1 + plan.2 ≤ budget ∧ need.1 ≤ plan.1 ∧ need.2 ≤ plan.2

/-- A single answer covers both possibilities exactly when the larger
requirement for each recipient fits together with the other one. -/
theorem common_iff (budget : Nat) (a b : Pair) :
    (∃ p, meets budget a p ∧ meets budget b p) ↔
    max a.1 b.1 + max a.2 b.2 ≤ budget := by
  constructor
  · rintro ⟨p, ha, hb⟩
    unfold meets at *
    omega
  · intro h
    exact ⟨(max a.1 b.1, max a.2 b.2),
      ⟨h, Nat.le_max_left .., Nat.le_max_left ..⟩,
      ⟨h, Nat.le_max_right .., Nat.le_max_right ..⟩⟩

/-- Evidence includes every input available before this single decision,
including the entire observed history. -/
theorem indistinguishable {E : Type} (choose : E → Pair) (x y : E)
    (budget : Nat) (a b : Pair) (same : x = y)
    (short : budget < max a.1 b.1 + max a.2 b.2) :
    ¬ (meets budget a (choose x) ∧ meets budget b (choose y)) := by
  subst y
  intro both
  exact (Nat.not_le_of_lt short) ((common_iff budget a b).mp ⟨_, both⟩)

def update (bounds : Pair) (dose : Nat) (success : Bool) : Pair :=
  if success then (bounds.1, min bounds.2 dose)
  else (max bounds.1 (dose + 1), bounds.2)

/-- Correct feedback preserves a fixed unknown threshold. A miss tells
us something even if it does not say how much more was needed. -/
theorem feedback (b : Pair) (dose need : Nat)
    (known : b.1 ≤ need ∧ need ≤ b.2) :
    let after := update b dose (decide (need ≤ dose))
    b.1 ≤ after.1 ∧ after.1 ≤ need ∧ need ≤ after.2 ∧ after.2 ≤ b.2 := by
  by_cases h : need ≤ dose <;> simp [update, h] <;> omega

theorem informative_miss (b : Pair) (dose need : Nat)
    (possible : b.1 ≤ dose) (miss : dose < need) :
    b.1 < (update b dose (decide (need ≤ dose))).1 := by
  simp [update, Nat.not_le_of_lt miss]
  omega

/-- A scorer can tell when the evidence alone would suffice for every
feasible pair. A recipient's highest feasible need is limited both by
its own history and by the other recipient's smallest possible need. -/
theorem guarantee_iff (budget : Nat) (lo hi : Pair)
    (valid : lo.1 ≤ hi.1 ∧ lo.2 ≤ hi.2 ∧ lo.1 + lo.2 ≤ budget) :
    (∃ p, ∀ n : Pair, lo.1 ≤ n.1 → n.1 ≤ hi.1 → lo.2 ≤ n.2 → n.2 ≤ hi.2 →
        n.1 + n.2 ≤ budget → meets budget n p) ↔
    min hi.1 (budget - lo.2) + min hi.2 (budget - lo.1) ≤ budget := by
  let x := min hi.1 (budget - lo.2)
  let y := min hi.2 (budget - lo.1)
  constructor
  · rintro ⟨p, all⟩
    have a := all (x, lo.2) (by dsimp [x]; omega) (by dsimp [x]; omega)
      (Nat.le_refl _) valid.2.1 (by dsimp [x]; omega)
    have b := all (lo.1, y) (Nat.le_refl _) valid.1 (by dsimp [y]; omega)
      (by dsimp [y]; omega) (by dsimp [y]; omega)
    simp only [meets, x, y] at a b
    omega
  · intro fits
    refine ⟨(x, y), fun n a b c d e => ⟨fits, ?_, ?_⟩⟩ <;> dsimp [x, y] <;> omega

/-- Constant rates, no initial reserves, and a single divisible supply
in whole units. Both must complete the same number of intervals. -/
def demand (rates : Pair) (ticks : Nat) : Pair :=
  (ticks * rates.1, ticks * rates.2)

theorem time_iff (budget ticks : Nat) (rates : Pair)
    (positive : 0 < rates.1 + rates.2) :
    (∃ p, meets budget (demand rates ticks) p) ↔
    ticks ≤ budget / (rates.1 + rates.2) := by
  rw [Nat.le_div_iff_mul_le positive, Nat.mul_add]
  constructor
  · rintro ⟨p, hp⟩
    unfold meets demand at hp
    dsimp at hp
    omega
  · intro h
    exact ⟨demand rates ticks, h, Nat.le_refl _, Nat.le_refl _⟩

theorem longest_common_time (budget : Nat) (rates : Pair)
    (positive : 0 < rates.1 + rates.2) :
    let t := budget / (rates.1 + rates.2)
    meets budget (demand rates t) (demand rates t) ∧
    ¬ ∃ p, meets budget (demand rates (t + 1)) p := by
  refine ⟨⟨?_, Nat.le_refl _, Nat.le_refl _⟩, ?_⟩
  · simp only [demand, ← Nat.mul_add]
    exact Nat.div_mul_le_self _ _
  · rw [time_iff _ _ _ positive]
    omega

open Foundation Revision

/-! A fixed registry supplies the grants. The trusted host identifies
the exact grant for each event. A proposal cannot add to the registry.
The local projection records the events evaluated by each grant. -/

deriving instance DecidableEq for Grant

structure Ledger where
  left : Nat
  history : Grant → List Event := fun _ => []
  log : List (Grant × Request) := []

def localRun (g : Grant) (es : List Event) := run g (initial g) es

def cost (row : Grant × Request) := charge row.2

def projection (g : Grant) (rows : List (Grant × Request)) :=
  rows.filterMap fun row => if row.1 = g then some row.2 else none

def route (registry : List Grant) (s : Ledger) (input : Grant × Event) : Ledger :=
  let g := input.1
  let events := s.history g
  let candidates := (step g (localRun g events).1 input.2).2
  let spent := (candidates.map charge).sum
  if g ∈ registry ∧ spent ≤ s.left then
    { left := s.left - spent
      history := fun k => if k = g then events ++ [input.2] else s.history k
      log := s.log ++ candidates.map (fun q => (g, q)) }
  else s

def consistent (registry : List Grant) (budget : Nat) (s : Ledger) : Prop :=
  (s.log.map cost).sum + s.left = budget ∧
  ∀ g, projection g s.log = (localRun g (s.history g)).2 ∧
    (g ∉ registry → s.history g = [])

private theorem append_event (g : Grant) (s : State) (events : List Event) (e : Event) :
    (run g s (events ++ [e])).2 =
      (run g s events).2 ++ (step g (run g s events).1 e).2 := by
  induction events generalizing s with
  | nil => simp [run]
  | cons h t ih => simp only [List.cons_append, run, ih, List.append_assoc]

private theorem project_append (g k : Grant) (log : List (Grant × Request))
    (qs : List Request) :
    projection k (log ++ qs.map (fun q => (g, q))) =
      projection k log ++ if k = g then qs else [] := by
  unfold projection
  rw [List.filterMap_append]
  by_cases h : k = g
  · subst k
    induction qs with
    | nil => simp
    | cons x xs ih => simp_all
  · induction qs with
    | nil => simp
    | cons x xs ih => simp_all [Ne.symm h]

theorem route_preserves {registry : List Grant} {budget : Nat} {s : Ledger}
    (valid : consistent registry budget s) (input : Grant × Event) :
    consistent registry budget (route registry s input) := by
  rcases input with ⟨g, e⟩
  unfold route
  dsimp only
  split
  · rename_i admitted
    constructor
    · rw [List.map_append, List.sum_append, List.map_map]
      have charges : cost ∘ (fun q => (g, q)) = charge := rfl
      rw [charges]
      dsimp only
      have balance := valid.1
      omega
    · intro k
      simp only [project_append, (valid.2 k).1]
      by_cases h : k = g
      · subst k
        simp [localRun, append_event, admitted.1]
      · simpa [h] using (valid.2 k).2
  · exact valid

def process (registry : List Grant) (budget : Nat) (inputs : List (Grant × Event)) :=
  inputs.foldl (route registry) { left := budget }

theorem shared_balance (registry : List Grant) (budget : Nat)
    (inputs : List (Grant × Event)) :
    consistent registry budget (process registry budget inputs) := by
  suffices ∀ s, consistent registry budget s →
      consistent registry budget (inputs.foldl (route registry) s) by
    exact this _ (by simp [consistent, projection, localRun, run])
  induction inputs with
  | nil => exact fun _ h => h
  | cons x xs ih => exact fun _ h => ih _ (route_preserves h x)

/-- The common gate preserves each local grant's own cumulative cap. -/
theorem individual_limit (registry : List Grant) (budget : Nat)
    (inputs : List (Grant × Event)) (g : Grant) :
    let s := process registry budget inputs
    ((projection g s.log).map charge).sum + (localRun g (s.history g)).1.left = g.units := by
  dsimp only
  rw [((shared_balance registry budget inputs).2 g).1]
  exact Revision.conservation g (initial g) _

/-- Every actual charge still has its own earlier proposal, matching
approval, and request in the corresponding grant's event history. -/
theorem separate_authority (registry : List Grant) (budget : Nat)
    (inputs : List (Grant × Event)) (g : Grant) (q : Request)
    (accepted : (g, q) ∈ (process registry budget inputs).log) :
    let events := (process registry budget inputs).history g
    g ∈ registry ∧ ∃ a b c d n now,
      events = a ++ .propose g.caller q.rule :: (b ++ .approve g.owner g.id n q.rule ::
        (c ++ .request now q :: d)) ∧
      n = (run g (initial g) a).1.serial + 1 ∧ g.owner ≠ g.caller ∧ Within g now q := by
  have h := (shared_balance registry budget inputs).2 g
  have localCharge : q ∈ (localRun g ((process registry budget inputs).history g)).2 := by
    rw [← h.1]
    exact List.mem_filterMap.mpr ⟨(g, q), accepted, by simp⟩
  constructor
  · apply Classical.byContradiction
    intro absent
    rw [h.2 absent] at localCharge
    simp [localRun, run] at localCharge
  · exact authority_boundary localCharge

end Allocation
