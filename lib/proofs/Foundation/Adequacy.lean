-- SPDX-License-Identifier: MPL-2.0

import Foundation.Purpose

/- A rule can be followed, an outcome can be observed, and an outcome
   can be guaranteed. Each statement quantifies over different choices. -/
namespace Purpose

variable {World Report : Type}

/-- The strongest sound positive test on a report that can occur.
    An observation outside the model certifies nothing. -/
def Certifies (see : World → Report) (goal : World → Bool) (r : Report) (answer : Bool) :=
  (∃ w, see w = r) ∧ ∀ w, see w = r → goal w = answer

theorem strongest (see : World → Report) (goal : World → Bool)
    (accept : Report → Bool) :
    (∀ w, accept (see w) = true → goal w = true) ↔
    ∀ w, accept (see w) = true → Certifies see goal (see w) true := by
  constructor
  · intro ok x pass
    exact ⟨⟨x, rfl⟩, fun y same => ok y (same.symm ▸ pass)⟩
  · exact fun h x pass => (h x pass).2 x rfl

theorem ambiguous {see : World → Report} {goal : World → Bool} {x y : World}
    (same : see x = see y) (different : goal x ≠ goal y) :
    ∀ b, ¬ Certifies see goal (see x) b := by
  intro b h
  exact different ((h.2 x rfl).trans (h.2 y same.symm).symm)

/-- With two possible actions, failure has a small witness. One world
    rules out one action and another with the same report rules out the
    other. The two worlds can coincide. -/
theorem binary (see : World → Report) (meets : World → Bool → Prop) :
    Can see meets ↔ ∀ x y, see x = see y → ∃ b, meets x b ∧ meets y b := by
  rw [common]
  constructor
  · intro h x y same
    obtain ⟨b, ok⟩ := h (see x)
    exact ⟨b, ok x rfl, ok y same.symm⟩
  · intro pairs r
    by_cases h : ∃ x, see x = r ∧ ¬ meets x false
    · obtain ⟨x, hx, no⟩ := h
      refine ⟨true, fun y hy => ?_⟩
      obtain ⟨(_ | _), left, right⟩ := pairs x y (hx.trans hy.symm)
      · exact absurd left no
      · exact right
    · exact ⟨false, fun x hx => Classical.byContradiction fun no => h ⟨x, hx, no⟩⟩

namespace Soil

-- Two evenings in isolation. The index starts at two. Each signed
-- change is the day's net effect without irrigation. Negative levels
-- represent a deficit. Water adds one unit that carries into day two.
structure Weather where
  first : Int
  second : Int

abbrev Plan := Bool × Bool

def dose (b : Bool) : Int := if b then 1 else 0
def dusk (w : Weather) (a : Bool) := 2 + w.first + dose a
def finish (w : Weather) (p : Plan) := dusk w p.1 + w.second + dose p.2
def band (n : Int) := decide (1 ≤ n ∧ n ≤ 3)
def goal (w : Weather) (p : Plan) := band (dusk w p.1) && band (finish w p)
def scheduled (p : Plan) := p.1 || p.2

-- Judge the proposed rule on all physical deliveries, independently
-- of a particular controller's grants. There are three passing plans.
def Adequate (w : Weather) := ∀ p, scheduled p = true → goal w p = true
def Necessary (w : Weather) := ∀ p, goal w p = true → scheduled p = true

def bounds (w : Weather) : Bool :=
  let x := dusk w false
  let y := finish w (false, false)
  decide (1 ≤ x ∧ x ≤ 2 ∧ 0 ≤ y ∧ y ≤ 1)

/-- Exact assumptions for one delivery in the window to suffice. These
    bounds include both a late first delivery and two deliveries. -/
theorem adequate (w : Weather) : Adequate w ↔ bounds w = true := by
  constructor
  · intro h
    have late := h (false, true) rfl
    have both := h (true, true) rfl
    simp [goal, bounds, band, finish, dusk, dose] at late both ⊢
    omega
  · intro h
    rintro ⟨(_ | _), (_ | _)⟩ pass <;>
      simp [scheduled, goal, bounds, band, finish, dusk, dose] at pass h ⊢ <;> omega

theorem necessary (w : Weather) : Necessary w ↔ goal w (false, false) = false := by
  constructor
  · intro h
    cases e : goal w (false, false) with
    | false => rfl
    | true => exact absurd (h _ e) (by decide)
  · intro h
    rintro ⟨(_ | _), (_ | _)⟩ ok <;> first | rfl | exact absurd ok (by simp [h])

/-- The delivery record alone agrees with the outcome for every plan
    exactly under this narrower environmental assumption. -/
theorem equivalent (w : Weather) :
    (∀ p, scheduled p = goal w p) ↔
      1 ≤ dusk w false ∧ dusk w false ≤ 2 ∧ finish w (false, false) = 0 := by
  have iff : (∀ p, scheduled p = goal w p) ↔ Adequate w ∧ Necessary w := by
    constructor
    · intro h
      exact ⟨fun p => (h p) ▸ id, fun p => (h p) ▸ id⟩
    · rintro ⟨enough, needs⟩ p
      exact Bool.eq_iff_iff.mpr ⟨enough p, needs p⟩
  rw [iff, adequate, necessary, ← Bool.not_eq_true]
  simp [bounds, goal, band]
  omega

def mild : Weather := ⟨-1, -1⟩
def heat : Weather := ⟨-2, -2⟩
def soaked : Weather := ⟨1, 1⟩
def rain : Weather := ⟨1, 0⟩

theorem discrepancies :
    Adequate mild ∧ Necessary mild ∧
    scheduled (true, false) = true ∧ goal heat (true, false) = false ∧
    goal soaked (true, false) = false ∧
    scheduled (false, false) = false ∧ goal rain (false, false) = true := by
  rw [adequate, necessary]
  decide

inductive Sensor where
  | hidden | low | status | level
  deriving DecidableEq

def Sensor.read (sensor : Sensor) (n : Int) : Option Int :=
  match sensor with
  | .hidden => none
  | .low => some (dose (decide (n ≤ 1)))
  | .status => some (dose (band n))
  | .level => some n

def Sensor.reveals (s : Sensor) := s = .status ∨ s = .level

theorem Sensor.sufficient (s : Sensor) (h : s.reveals) {x y : Int}
    (same : s.read x = s.read y) : band x = band y := by
  rcases h with rfl | rfl
  · cases hx : band x <;> cases hy : band y <;> simp_all [read, dose]
  · simp [read] at same
    rw [same]

theorem Sensor.blind (s : Sensor) (h : ¬ s.reveals) : s.read 0 = s.read 1 := by
  cases s <;> first | rfl | simp [reveals] at h

-- Delivery receipts are always available. An observer may receive a
-- different instrument at each dusk. The schedule is part of the report.
abbrev Run := Weather × Plan

def report (first second : Sensor) (r : Run) :=
  (r.2, first.read (dusk r.1 r.2.1), second.read (finish r.1 r.2))

def outcome (r : Run) := goal r.1 r.2

def Observable (first second : Sensor) :=
  Can (report first second) (fun r answer => answer = outcome r)

/-- Even the exact final level and both delivery receipts can hide an
    earlier excursion. These two runs both end at two. -/
theorem recovered :
    let x : Run := (⟨-2, 1⟩, false, true)
    let y : Run := (⟨-1, 0⟩, false, true)
    report .hidden .level x = report .hidden .level y ∧
    outcome x = false ∧ outcome y = true ∧
    ∀ b, ¬ Certifies (report .hidden .level) outcome (report .hidden .level x) b := by
  exact ⟨rfl, rfl, rfl, ambiguous (y := (⟨-1, 0⟩, false, true)) rfl (by decide)⟩

theorem observable (first second : Sensor) :
    Observable first second ↔ first.reveals ∧ second.reveals := by
  rw [Observable, exactAnswer]
  constructor
  · intro fine
    constructor
    · apply Classical.byContradiction
      intro h
      have same := fine (⟨-2, 1⟩, false, true) (⟨-1, 0⟩, false, true)
        (by exact congrArg (fun v => ((false, true), v, second.read 2)) (first.blind h))
      exact absurd same (by decide)
    · apply Classical.byContradiction
      intro h
      have same := fine (⟨-1, -2⟩, false, true) (mild, false, true)
        (by exact congrArg (fun v => ((false, true), first.read 1, v)) (second.blind h))
      exact absurd same (by decide)
  · rintro ⟨ha, hb⟩ ⟨w,p⟩ ⟨v,q⟩ same
    simp only [report, Prod.mk.injEq] at same
    obtain ⟨rfl, hx, hy⟩ := same
    change goal w p = goal v p
    unfold goal
    rw [first.sufficient ha hx, second.sufficient hb hy]

structure Access where
  supply : Nat
  grants : Plan

def allowed (access : Access) (p : Plan) : Bool :=
  (!p.1 || access.grants.1) && (!p.2 || access.grants.2) &&
  decide (p.1.toNat + p.2.toNat ≤ access.supply)

-- A controller must choose its first dose before it can inspect the
-- first reading. It never sees the second reading in time to act on it.
abbrev Requirement := Weather → Plan → Bool

def meets (a : Access) (want : Requirement) (w : Weather) (p : Plan) :=
  allowed a p && want w p

def Feasible (forecast : World → Weather) (a : Access) (read : Int → Report)
    (want : Requirement) :=
  ∃ first, Can (fun i => read (dusk (forecast i) first))
    (fun i second => meets a want (forecast i) (first, second) = true)

/-- For an arbitrary number of weather patterns, fix one first action
    across all of them. Every indistinguishable pair must share a second
    action. This pair test relies on there being just two second actions. -/
theorem feasible (forecast : World → Weather) (a : Access) (read : Int → Report)
    (want : Requirement) :
    Feasible forecast a read want ↔ ∃ first, ∀ i j,
      read (dusk (forecast i) first) = read (dusk (forecast j) first) →
      ∃ b, meets a want (forecast i) (first, b) = true ∧
        meets a want (forecast j) (first, b) = true := by
  unfold Feasible
  exact exists_congr fun _ => binary _ _

def pair (u v : Weather) : Bool → Weather
  | false => u
  | true => v

-- For the comparison with Rust, eliminate the policy function entirely.
theorem two (u v : Weather) (a : Access) (read : Int → Report) (want : Requirement) :
    Feasible (pair u v) a read want ↔ ∃ x y z : Bool,
      meets a want u (x,y) = true ∧ meets a want v (x,z) = true ∧
      (read (dusk u x) = read (dusk v x) → y = z) := by
  constructor
  · rintro ⟨x, choose, ok⟩
    exact ⟨x, _, _, ok false, ok true, fun same => congrArg choose same⟩
  · rintro ⟨x, y, z, left, right, agree⟩
    classical
    refine ⟨x, fun r => if r = read (dusk u x) then y else z, ?_⟩
    rintro (_ | _)
    · simpa [pair] using left
    · change meets a want v (x, if read (dusk v x) = read (dusk u x) then y else z) = true
      split
      · rename_i h
        rw [agree h.symm]
        exact right
      · exact right

/-- Mild weather needs a dose. The rainy tray can take none. One
    reading before the second decision is enough precisely when it
    separates the two levels. Extra water cannot replace the reading. -/
theorem feedback (a : Access) (read : Int → Report) :
    Feasible (pair mild rain) a read goal ↔
      a.grants.2 = true ∧ 0 < a.supply ∧ read 1 ≠ read 3 := by
  rw [two]
  constructor
  · rintro ⟨x, y, z, left, right, same⟩
    have wet := (Bool.and_eq_true _ _).mp right |>.2
    have dry := (Bool.and_eq_true _ _).mp left |>.2
    have only : x = false ∧ y = true ∧ z = false := by
      cases x <;> cases y <;> cases z <;> revert dry wet <;> decide
    obtain ⟨rfl, rfl, rfl⟩ := only
    have access := (Bool.and_eq_true _ _).mp left |>.1
    simp [allowed] at access
    exact ⟨access.1, access.2, fun eq => Bool.noConfusion (same eq)⟩
  · rintro ⟨grant, supply, different⟩
    refine ⟨false, true, false, ?_, ?_, fun eq => absurd eq different⟩
    · exact (Bool.and_eq_true _ _).mpr ⟨by simpa [allowed, grant] using (show 1 ≤ a.supply from supply), rfl⟩
    · exact (Bool.and_eq_true _ _).mpr ⟨by simp [allowed], rfl⟩

def both (w : Weather) (p : Plan) := goal w p && scheduled p

theorem forcedWater (a : Access) (read : Int → Report) :
    ¬ Feasible (pair mild rain) a read both := by
  rw [two]
  rintro ⟨x, _, z, _, ok, _⟩
  have h := (Bool.and_eq_true _ _).mp ok |>.2
  cases x <;> cases z <;> revert h <;> decide

def full : Access := ⟨2, true, true⟩
def drying : Weather := ⟨-2, -1⟩

/-- Even a perfect reading after day one arrives too late if different
    first actions were necessary. Both cases are solvable in isolation. -/
theorem tooLate (read : Int → Report) :
    meets full goal drying (true, true) = true ∧
    meets full goal rain (false, false) = true ∧
    ¬ Feasible (pair drying rain) full read goal := by
  refine ⟨rfl, rfl, ?_⟩
  rw [two]
  rintro ⟨x, y, z, left, right, _⟩
  cases x <;> cases y <;> cases z <;> revert left right <;> decide

theorem heatDefeatsEveryPlan (p : Plan) : goal heat p = false := by
  rcases p with ⟨(_ | _), (_ | _)⟩ <;> decide

-- Verification and control can require different information even
-- when we use the very same sensor for each job.
theorem separate :
    Observable .status .status ∧
    ¬ Feasible (pair mild rain) full Sensor.status.read goal ∧
    Feasible (pair mild rain) full Sensor.low.read goal ∧
    report .low .low (mild, true, true) = report .low .low (rain, true, true) ∧
    goal mild (true, true) ≠ goal rain (true, true) := by
  rw [observable, feedback, feedback]
  unfold Sensor.reveals
  decide

end Soil
end Purpose
