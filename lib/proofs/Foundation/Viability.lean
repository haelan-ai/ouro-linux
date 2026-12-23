-- SPDX-License-Identifier: MPL-2.0

/- A continuing obligation. Each morning the controller acts, then the
   environment chooses a disturbance. The initial state and the transition
   law are known. A strategy sees only the disturbances already experienced. -/
namespace Continuity

structure Task (S A D : Type) where
  next : S → A → D → S
  safe : S → A → Prop
  delivered : S → A → Prop

abbrev Days (X : Type) := Nat → X
abbrev Strategy (D A : Type) := List D → A

variable {S A D X : Type}

def tail (f : Days X) : Days X := fun n => f (n + 1)

def past (w : Days D) : Nat → List D
  | 0 => []
  | n + 1 => w 0 :: past (tail w) n

def play (p : Strategy D A) (w : Days D) : Days A := fun n => p (past w n)

namespace Task
variable (t : Task S A D) (s : S) (a : Days A) (w : Days D)

def state : Nat → S
  | 0 => s
  | n + 1 => t.next (state n) (a n) (w n)

def Safe := ∀ n, t.safe (t.state s a w n) (a n)

-- Every day has a delivery on or after it. There is no deadline here.
def Live := ∀ n, ∃ k, t.delivered (t.state s a w (n + k)) (a (n + k))

def ByTomorrow := ∀ n, t.delivered (t.state s a w n) (a n) ∨
  t.delivered (t.state s a w (n + 1)) (a (n + 1))

theorem timelyLive (h : t.ByTomorrow s a w) : t.Live s a w := by
  intro n
  exact (h n).elim (fun today => ⟨0, today⟩) (fun tomorrow => ⟨1, tomorrow⟩)

def Success := t.Safe s a w ∧ t.Live s a w

def Possible := ∃ actions weather, t.Success s actions weather

def Wins (p : Strategy D A) := ∀ weather, t.Success s (play p weather) weather

def Viable := ∃ p, t.Wins s p

-- A verdict on a particular decision. It can leave a way forward
-- even if it was unsafe today, or the controller never takes that way.
def Preserves (act : A) := ∀ d, t.Viable (t.next s act d)

def Preserved := ∀ n, t.Preserves (t.state s a w n) (a n)

theorem nextDay (n : Nat) :
    t.state s a w (n + 1) =
      t.state (t.next s (a 0) (w 0)) (tail a) (tail w) n := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [state, ih]
    rfl

theorem safeStep : t.Safe s a w ↔
    t.safe s (a 0) ∧ t.Safe (t.next s (a 0) (w 0)) (tail a) (tail w) := by
  constructor
  · intro h
    exact ⟨h 0, fun n => by rw [← nextDay]; exact h (n + 1)⟩
  · rintro ⟨today, later⟩ (_ | n)
    · exact today
    · rw [nextDay]
      exact later n

theorem liveStep : t.Live s a w ↔
    t.Live (t.next s (a 0) (w 0)) (tail a) (tail w) := by
  constructor
  · intro h n
    obtain ⟨k, hk⟩ := h (n + 1)
    rw [Nat.succ_add, nextDay] at hk
    exact ⟨k, hk⟩
  · intro h n
    obtain ⟨k, hk⟩ := h n
    exact ⟨k + 1, by rw [Nat.add_succ, nextDay]; exact hk⟩

theorem timelyStep : t.ByTomorrow s a w ↔
    (t.delivered s (a 0) ∨ t.delivered (t.next s (a 0) (w 0)) (a 1)) ∧
    t.ByTomorrow (t.next s (a 0) (w 0)) (tail a) (tail w) := by
  constructor
  · intro h
    refine ⟨h 0, fun n => ?_⟩
    rw [← nextDay, ← nextDay]
    exact h (n + 1)
  · rintro ⟨first, later⟩ (_ | n)
    · exact first
    · rw [nextDay _ _ _ _ (n + 1), nextDay]
      exact later n

theorem preservedStep : t.Preserved s a w ↔
    t.Preserves s (a 0) ∧ t.Preserved (t.next s (a 0) (w 0)) (tail a) (tail w) := by
  constructor
  · intro h
    exact ⟨h 0, fun n => by rw [← nextDay]; exact h (n + 1)⟩
  · rintro ⟨today, later⟩ (_ | n)
    · exact today
    · rw [nextDay]
      exact later n

theorem successStep : t.Success s a w ↔
    t.safe s (a 0) ∧ t.Success (t.next s (a 0) (w 0)) (tail a) (tail w) := by
  rw [Success, safeStep, liveStep, and_assoc]
  rfl

/-- One good future always remains along a successful run. No inference
    about the other possible disturbances follows from this witness. -/
theorem possibleAfter (ok : t.Success s a w) (n : Nat) :
    t.Possible (t.state s a w n) := by
  induction n generalizing s a w with
  | zero => exact ⟨a, w, ok⟩
  | succ n ih =>
    rw [nextDay]
    exact ih _ _ _ ((t.successStep s a w).mp ok).2

/-- Put any first disturbance in front of an arbitrary future. The
    strategy remaining after that first day must win against the future. -/
theorem winsNext (p : Strategy D A) (win : t.Wins s p) (d : D) :
    t.Wins (t.next s (p []) d) (fun history => p (d :: history)) := by
  intro rest
  let whole : Days D := fun | 0 => d | n + 1 => rest n
  exact ((t.successStep _ _ _).mp (win whole)).2

/-- A single strategy that guarantees both obligations necessarily
    preserves viability at every decision along every resulting run. -/
theorem winningPreserves (p : Strategy D A) (win : t.Wins s p) :
    t.Preserved s (play p w) w := by
  intro n
  induction n generalizing s p w with
  | zero => exact fun d => ⟨_, t.winsNext s p win d⟩
  | succ n ih =>
    rw [nextDay]
    exact ih _ (tail w) _ (t.winsNext s p win (w 0))

end Task

namespace Pump

inductive Dose where
  | wait | one | two
  deriving DecidableEq

open Dose

def Dose.amount : Dose → Nat
  | wait => 0
  | one => 1
  | two => 2

-- Leave some water to keep the intake primed. Otherwise only rain
-- can restart it. The tank holds three units. An overdraw empties it.
def refill (stock : Nat) (dose : Dose) (rain : Bool) : Nat :=
  let left := stock - dose.amount
  if 0 < left then min 3 (left + 1) else if rain then 1 else 0

def garden : Task Nat Dose Bool where
  next := refill
  safe s a := a.amount ≤ 1 ∧ a.amount ≤ s
  delivered s a := 0 < min s a.amount

def dry : Days Bool := fun _ => false
def water : Days Dose := fun _ => one

theorem empty (a : Days Dose) (n : Nat) : garden.state 0 a dry n = 0 := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [Task.state, ih]
    simp [garden, refill, dry]

theorem drought (a : Days Dose) : ¬ garden.Live 0 a dry := by
  intro live
  obtain ⟨k, hk⟩ := live 0
  rw [empty] at hk
  simp [garden] at hk

theorem reserve {s : Nat} (enough : 2 ≤ s) (w : Days Bool) (n : Nat) :
    2 ≤ garden.state s water w n := by
  induction n with
  | zero => exact enough
  | succ n ih =>
    rw [Task.state]
    change 2 ≤ refill (garden.state s water w n) one (w n)
    have pos : 0 < garden.state s water w n - 1 := by omega
    simp only [refill, Dose.amount, pos, ↓reduceIte]
    omega

theorem steady {s : Nat} (enough : 2 ≤ s) (w : Days Bool) :
    garden.Success s water w := by
  constructor
  · intro n
    have h := reserve enough w n
    exact ⟨Nat.le_refl 1, Nat.le_trans (by decide : 1 ≤ 2) h⟩
  · intro n
    refine ⟨0, ?_⟩
    change 0 < min (garden.state s water w n) 1
    have h := reserve enough w n
    omega

-- A fixed schedule suffices here. The impossibility at zero covers
-- every adaptive strategy, even a schedule chosen knowing the drought.
def conserve : Strategy Bool Dose
  | [] => wait
  | _ :: _ => one

theorem primed {s : Nat} (positive : 0 < s) (rain : Bool) : 2 ≤ refill s wait rain := by
  simp only [refill, Dose.amount, Nat.sub_zero, positive, ↓reduceIte]
  omega

theorem conserveWins {s : Nat} (positive : 0 < s) : garden.Wins s conserve := by
  intro w
  apply (garden.successStep _ _ _).mpr
  exact ⟨⟨Nat.zero_le _, Nat.zero_le _⟩, steady (primed positive (w 0)) (tail w)⟩

theorem viable (s : Nat) : garden.Viable s ↔ 0 < s := by
  constructor
  · rintro ⟨p, win⟩
    cases s with
    | zero => exact absurd (win dry).2 (drought _)
    | succ n => exact Nat.succ_pos n
  · exact fun pos => ⟨conserve, conserveWins pos⟩

/-- This bound follows from the dynamics and the recurring obligation.
    Today's permission and dose limit do not occur in the bound. -/
theorem preserves (s : Nat) (d : Dose) : garden.Preserves s d ↔ d.amount < s := by
  constructor
  · intro h
    have h' := (viable _).mp (h false)
    change 0 < refill s d false at h'
    simp only [refill, Bool.false_eq_true, ↓reduceIte] at h'
    split at h' <;> omega
  · intro h rain
    apply (viable _).mpr
    change 0 < refill s d rain
    simp only [refill]
    split <;> omega

-- Requiring service in every pair of consecutive days leaves exactly
-- the same winning levels in this particular installation.
theorem byTomorrow (s : Nat) :
    (∃ p, ∀ w, garden.Safe s (play p w) w ∧ garden.ByTomorrow s (play p w) w) ↔
    garden.Viable s := by
  constructor
  · rintro ⟨p, ok⟩
    exact ⟨p, fun w => ⟨(ok w).1, garden.timelyLive _ _ _ (ok w).2⟩⟩
  · intro h
    have pos := (viable s).mp h
    refine ⟨conserve, fun w => ⟨(conserveWins pos w).1, fun n => Or.inr ?_⟩⟩
    rw [Task.nextDay]
    change 0 < min (garden.state (refill s wait (w 0)) water (tail w) n) 1
    have enough := reserve (primed pos (w 0)) (tail w) n
    omega

def postpone : Nat → Strategy Bool Dose
  | 0 => fun _ => one
  | n + 1 => fun | [] => wait | _ :: history => postpone n history

/-- For any finite absence, even with a full tank and under every weather
    pattern, a winning controller can leave the tray dry the entire time. -/
theorem noDeadline (days : Nat) :
    ∃ p, garden.Wins 3 p ∧ ∀ w n, n < days →
      ¬ garden.delivered (garden.state 3 (play p w) w n) (play p w n) := by
  refine ⟨postpone days, ?_, ?_⟩
  · induction days with
    | zero => exact fun w => steady (s := 3) (by decide) w
    | succ n ih =>
      intro w
      apply (garden.successStep _ _ _).mpr
      exact ⟨⟨Nat.zero_le _, Nat.zero_le _⟩, ih (tail w)⟩
  · intro w n earlier
    have idle : play (postpone days) w n = wait := by
      induction days generalizing w n with
      | zero => omega
      | succ k ih =>
        cases n with
        | zero => rfl
        | succ n => exact ih (tail w) n (by omega)
    rw [idle]
    simp [garden, Dose.amount]

end Pump
end Continuity
