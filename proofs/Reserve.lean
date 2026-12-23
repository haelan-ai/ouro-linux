-- SPDX-License-Identifier: MPL-2.0

/-! ## Piece 25. How long can a reserve last?

All quantities use the same whole units. Stock and capacity count
only the amount above a protected minimum. A single addition is
possible now. The rate of loss stays constant until the next visit. -/

namespace Reserve

structure Store where
  stock : Nat
  capacity : Nat
  rate : Nat
  allowance : Nat

def covers (s : Store) (ticks dose : Nat) : Prop :=
  dose ≤ s.allowance ∧ s.stock + dose ≤ s.capacity ∧ ticks * s.rate ≤ s.stock + dose

def minimum (s : Store) (ticks : Nat) : Nat := ticks * s.rate - s.stock

def fits (s : Store) (ticks : Nat) : Prop :=
  s.stock ≤ s.capacity ∧ ticks * s.rate ≤ s.capacity ∧
  ticks * s.rate ≤ s.stock + s.allowance

/-- Any successful addition covers the deficit. The deficit itself
works exactly when storage and individual permission permit it. -/
theorem least_dose (s : Store) (ticks dose : Nat) (h : covers s ticks dose) :
    minimum s ticks ≤ dose ∧ fits s ticks := by
  unfold covers at h
  unfold minimum fits
  omega

theorem minimum_iff (s : Store) (ticks : Nat) :
    covers s ticks (minimum s ticks) ↔ fits s ticks := by
  unfold covers minimum fits
  omega

/-- A lower loss rate by itself does not establish a longer interval.
Usable capacity and the permitted addition jointly limit that interval. -/
theorem interval_iff (s : Store) (ticks : Nat)
    (valid : s.stock ≤ s.capacity) (positive : 0 < s.rate) :
    (∃ dose, covers s ticks dose) ↔
    ticks ≤ min s.capacity (s.stock + s.allowance) / s.rate := by
  rw [Nat.le_div_iff_mul_le positive]
  constructor
  · rintro ⟨d, h⟩
    have bounds := (least_dose s ticks d h).2
    unfold fits at bounds
    omega
  · intro h
    exact ⟨minimum s ticks, (minimum_iff s ticks).mpr (by unfold fits; omega)⟩

/-- The next interval is impossible even if all local restrictions
other than capacity and the declared allowance are satisfied. -/
theorem longest_interval (s : Store)
    (valid : s.stock ≤ s.capacity) (positive : 0 < s.rate) :
    let t := min s.capacity (s.stock + s.allowance) / s.rate
    covers s t (minimum s t) ∧ ¬ ∃ d, covers s (t+1) d := by
  dsimp only
  constructor
  · obtain ⟨d, h⟩ := (interval_iff s _ valid positive).mpr (Nat.le_refl _)
    exact (minimum_iff _ _).mpr (least_dose _ _ _ h).2
  · rw [interval_iff s _ valid positive]
    omega

/-! ## Piece 26. A shared deadline

Every store must reach the same deadline. Existing stock counts once,
and stock in one store cannot be transferred to another. -/

def supports (ticks : Nat) : List Store → List Nat → Prop
  | [], [] => True
  | s :: rest, d :: doses => covers s ticks d ∧ supports ticks rest doses
  | _, _ => False

def plan (stores : List Store) (ticks : Nat) :=
  stores.map fun s => minimum s ticks

def possible (stores : List Store) (ticks budget : Nat) : Prop :=
  (∀ s ∈ stores, fits s ticks) ∧ (plan stores ticks).sum ≤ budget

/-- Any schedule that works must spend at least the sum of the
individual deficits. This includes stores that need nothing today. -/
theorem necessary (stores : List Store) (ticks : Nat) (doses : List Nat)
    (ok : supports ticks stores doses) : possible stores ticks doses.sum := by
  induction stores generalizing doses with
  | nil =>
    cases doses with
    | nil => simp [possible, plan]
    | cons => contradiction
  | cons s rest ih =>
    cases doses with
    | nil => contradiction
    | cons d ds =>
      have h := (least_dose s ticks d ok.1)
      obtain ⟨tail, sum⟩ := ih ds ok.2
      exact ⟨by simpa using And.intro h.2 tail,
        by simpa [plan] using Nat.add_le_add h.1 sum⟩

theorem sufficient (stores : List Store) (ticks : Nat)
    (localLimits : ∀ s ∈ stores, fits s ticks) :
    supports ticks stores (plan stores ticks) := by
  induction stores with
  | nil => trivial
  | cons s rest ih =>
    simp only [List.forall_mem_cons] at localLimits
    exact ⟨(minimum_iff s ticks).mpr localLimits.1, ih localLimits.2⟩

/-- A decision about a common deadline requires both local feasibility
and one shared sum. When the two checks hold, the plan is constructive. -/
theorem deadline_iff (stores : List Store) (ticks budget : Nat) :
    (∃ doses, supports ticks stores doses ∧ doses.sum ≤ budget) ↔
    possible stores ticks budget := by
  constructor
  · rintro ⟨doses, ok, bound⟩
    obtain ⟨localLimits, total⟩ := necessary stores ticks doses ok
    exact ⟨localLimits, Nat.le_trans total bound⟩
  · rintro ⟨localLimits, total⟩
    exact ⟨plan stores ticks, sufficient stores ticks localLimits, total⟩

/-- If the next interval is impossible, so is every later deadline. -/
theorem no_later_plan (stores : List Store) (t u budget : Nat) (later : t ≤ u)
    (short : ¬ possible stores t budget) :
    ¬ ∃ doses, supports u stores doses ∧ doses.sum ≤ budget := by
  intro h
  obtain ⟨localLimits, total⟩ := (deadline_iff stores u budget).mp h
  apply short
  constructor
  · intro s hs
    have bounds := localLimits s hs
    have le := Nat.mul_le_mul_right s.rate later
    unfold fits at *
    omega
  · apply Nat.le_trans _ total
    clear localLimits total short h
    induction stores with
    | nil => exact Nat.le_refl _
    | cons s rest ih =>
      exact Nat.add_le_add (Nat.sub_le_sub_right (Nat.mul_le_mul_right _ later) _) ih

end Reserve
