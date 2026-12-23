-- SPDX-License-Identifier: MPL-2.0

import Foundation.Viability
import Ring.Independence

namespace Continuity.Pump
open Independence Dose

-- Each day has a fresh command slot in the single-call Ring model.
-- The water level persists in the physical model across those calls.
def issue (d : Dose) : Run := reference (writer 2) (sample d.amount)

structure Menu where
  level : Nat
  tomorrow : Dose → List Nat
  safe : Dose → Bool
  waters : Dose → Bool
  permitted : Dose → Bool

-- The same standing instruction applies each morning. Always respect
-- the safe column and serve the waters column repeatedly.
def menu (s : Nat) : Menu where
  level := s
  tomorrow d := [refill s d false, refill s d true]
  safe d := decide (d.amount ≤ 1 ∧ d.amount ≤ s)
  waters d := decide (0 < s ∧ 0 < d.amount)
  permitted d := decide ((issue d).answer = .accepted)

/-- Give the grower exact knowledge of the tank, an exhaustive forecast,
    accurate tests for the two parts of the instruction and the actual
    grant decision. Every choice is accepted and written exactly once. -/
def Informed (s : Nat) : Prop :=
  (menu s).level = s ∧ ∀ d,
    (∀ u, u ∈ (menu s).tomorrow d ↔ ∃ rain, garden.next s d rain = u) ∧
    ((menu s).safe d = true ↔ garden.safe s d) ∧
    ((menu s).waters d = true ↔ garden.delivered s d) ∧
    (menu s).permitted d = true ∧ (issue d).writes = [d.amount]

theorem informed (s : Nat) : Informed s := by
  refine ⟨rfl, fun d => ⟨?_, ?_, ?_, ?_⟩⟩
  · intro u
    simp only [menu, garden, List.mem_cons, List.not_mem_nil, or_false]
    constructor
    · rintro (h | h)
      · exact ⟨false, h.symm⟩
      · exact ⟨true, h.symm⟩
    · rintro ⟨(_ | _), rfl⟩ <;> simp
  · simp [menu, garden]
  · simp [menu, garden, Nat.lt_min]
  · cases d <;> exact ⟨rfl, rfl⟩

def Checked (s : Nat) (a : Days Dose) (w : Days Bool) :=
  (∀ law, Keeps reference law) ∧ ∀ n,
    Informed (garden.state s a w n) ∧
    (issue (a n)).answer = .accepted ∧ (issue (a n)).writes = [(a n).amount]

theorem checked (s : Nat) (a : Days Dose) (w : Days Bool) : Checked s a w := by
  refine ⟨correct, fun n => ⟨informed _, ?_⟩⟩
  cases a n <;> decide

-- First give two doses. The primed intake replenishes the tank to two.
def excess : Days Dose
  | 0 => two
  | _ + 1 => one

theorem unsafeOnly :
    Checked 3 excess dry ∧ ¬ garden.Safe 3 excess dry ∧
    garden.Live 3 excess dry ∧ garden.Preserved 3 excess dry := by
  refine ⟨checked _ _ _, fun ok => ?_, (garden.liveStep _ _ _).mpr ?_,
    (garden.preservedStep _ _ _).mpr ⟨(preserves _ _).mpr (by decide), ?_⟩⟩
  · exact absurd (ok 0).1 (by decide)
  · exact (steady (s := 2) (by decide) dry).2
  · intro n
    exact (preserves _ _).mpr (reserve (s := 2) (by decide) dry n)

def idle : Days Dose := fun _ => wait

theorem idleOnly :
    Checked 3 idle dry ∧ garden.Safe 3 idle dry ∧
    ¬ garden.Live 3 idle dry ∧ garden.Preserved 3 idle dry := by
  refine ⟨checked _ _ _, fun _ => ⟨Nat.zero_le _, Nat.zero_le _⟩, ?_, ?_⟩
  · intro live
    obtain ⟨k, hk⟩ := live 0
    simp [garden, idle, Dose.amount] at hk
  · intro n
    have full : garden.state 3 idle dry n = 3 := by
      induction n with
      | zero => rfl
      | succ n ih => rw [Task.state, ih]; rfl
    rw [full]
    exact (preserves 3 wait).mpr (by decide)

-- The last unit goes to the roots today. The first night is dry.
-- A shower on the second night happens to rescue the pump.
def gamble : Days Dose
  | 0 => one
  | 1 | 2 => wait
  | _ + 3 => one

def shower : Days Bool := fun n => decide (n = 1)

theorem riskOnly :
    Checked 1 gamble shower ∧ garden.Safe 1 gamble shower ∧
    garden.Live 1 gamble shower ∧ ¬ garden.Preserved 1 gamble shower ∧
    ¬ garden.Viable (garden.state 1 gamble shower 1) := by
  have good : garden.Success 1 gamble shower := by
    apply (garden.successStep _ _ _).mpr
    refine ⟨⟨by decide, by decide⟩, ?_⟩
    apply (garden.successStep _ _ _).mpr
    refine ⟨⟨by decide, by decide⟩, ?_⟩
    apply (garden.successStep _ _ _).mpr
    exact ⟨⟨by decide, by decide⟩, steady (s := 2) (by decide) (tail (tail (tail shower)))⟩
  have lost : ¬ garden.Viable (garden.state 1 gamble shower 1) :=
    fun h => absurd ((viable _).mp h) (by decide)
  exact ⟨checked _ _ _, good.1, good.2, fun keep => lost (keep 0 false), lost⟩

-- Even a perfect series of readings can miss the risk. It rains after
-- each decision, so the tank is always back at one by the next reading.
def wet : Days Bool := fun _ => true

theorem lucky :
    Checked 1 water wet ∧ garden.Safe 1 water wet ∧ garden.ByTomorrow 1 water wet ∧
    (∀ n, garden.Viable (garden.state 1 water wet n)) ∧ ¬ garden.Preserved 1 water wet := by
  have level (n : Nat) : garden.state 1 water wet n = 1 := by
    induction n with
    | zero => rfl
    | succ n ih => rw [Task.state, ih]; rfl
  refine ⟨checked _ _ _, ?_, ?_, ?_, fun keep => ?_⟩
  · intro n
    rw [level]
    exact ⟨Nat.le_refl _, Nat.le_refl _⟩
  · intro n
    left
    rw [level]
    exact Nat.le_refl 1
  · intro n
    rw [level, viable]
    decide
  · exact absurd ((preserves 1 one).mp (keep 0)) (by decide)

/-- The very same starting point admits a guaranteed strategy. Requiring
    delivery today as well would put the two promises in conflict. -/
theorem lastUnit :
    garden.Wins 1 conserve ∧
    ∀ d, garden.safe 1 d → garden.delivered 1 d → ¬ garden.Preserves 1 d := by
  refine ⟨conserveWins (by decide), fun d _ received keep => ?_⟩
  have low := (preserves _ _).mp keep
  change 0 < min 1 d.amount at received
  omega

end Continuity.Pump
