-- SPDX-License-Identifier: MPL-2.0

import Ring.Viability

/- Three individual days followed by one day repeated forever. Prove
   when the tail reaches a fixed point before scoring recurrence. -/
namespace Continuity.Pump.Cases
open Dose

abbrev Day := Dose × Bool

def schedule (xs : List Day) (repeatDay : Day) : Days Day :=
  fun n => xs[n]?.getD repeatDay

structure Result where
  finalLevel : Nat
  safe : Bool
  live : Bool
  preserved : Bool
  today : Bool
  timely : Bool

def score (s : Nat) (days : List Day) (last : Day) : Result :=
  match days with
  | [] =>
    let waters := (menu s).waters last.1
    ⟨s, (menu s).safe last.1, waters, decide (last.1.amount < s), waters, waters⟩
  | d :: ds =>
    let rest := score (refill s d.1 d.2) ds last
    let today := (menu s).waters d.1
    { rest with
      safe := (menu s).safe d.1 && rest.safe
      preserved := decide (d.1.amount < s) && rest.preserved
      today
      timely := (today || rest.today) && rest.timely }

def Correct (s : Nat) (f : Days Day) (r : Result) : Prop :=
  let a := Prod.fst ∘ f
  let w := Prod.snd ∘ f
  (r.safe = true ↔ garden.Safe s a w) ∧
  (r.live = true ↔ garden.Live s a w) ∧
  (r.preserved = true ↔ garden.Preserved s a w) ∧
  (r.today = true ↔ garden.delivered s (a 0)) ∧
  (r.timely = true ↔ garden.ByTomorrow s a w)

theorem constant (s : Nat) (d : Day) (fixed : refill s d.1 d.2 = s) :
    Correct s (fun _ => d) (score s [] d) := by
  have level : ∀ n, garden.state s (fun _ => d.1) (fun _ => d.2) n = s := by
    intro n
    induction n with
    | zero => rfl
    | succ n ih => rw [Task.state, ih]; exact fixed
  obtain ⟨_, safe, waters, _⟩ := (informed s).2 d.1
  simp only [Correct, Function.comp_def, score, Task.Safe, Task.Live, Task.Preserved,
    Task.ByTomorrow, level, safe, waters, preserves, decide_eq_true_eq,
    forall_const, exists_const, or_self, and_self]

theorem sound (s : Nat) (xs : List Day) (d : Day)
    (fixed : refill (score s xs d).finalLevel d.1 d.2 = (score s xs d).finalLevel) :
    Correct s (schedule xs d) (score s xs d) := by
  induction xs generalizing s with
  | nil =>
    have eq : schedule [] d = fun _ => d := by funext n; simp [schedule]
    rw [eq]
    exact constant s d fixed
  | cons x xs ih =>
    obtain ⟨safe, live, keep, tomorrow, timely⟩ := ih (refill s x.1 x.2) fixed
    obtain ⟨_, allowed, today, _⟩ := (informed s).2 x.1
    unfold Correct
    dsimp only
    rw [Task.safeStep, Task.liveStep, Task.preservedStep, Task.timelyStep]
    simp only [score, Bool.and_eq_true, Bool.or_eq_true, decide_eq_true_eq]
    exact ⟨and_congr allowed safe, live, and_congr (preserves s x.1).symm keep,
      today, and_congr (or_congr today tomorrow) timely⟩

-- From any physically possible level, three repeats suffice for this
-- pump. This bound concerns the transition law, never a delivery deadline.
theorem settles (s : Nat) (bounded : s ≤ 3) (xs : List Day) (d : Day) :
    let level := (score s (xs ++ [d, d, d]) d).finalLevel
    refill level d.1 d.2 = level := by
  induction xs generalizing s with
  | nil =>
    have values : s = 0 ∨ s = 1 ∨ s = 2 ∨ s = 3 := by omega
    rcases values with rfl | rfl | rfl | rfl <;> rcases d with ⟨(_ | _ | _), (_ | _)⟩ <;> decide
  | cons x xs ih =>
    apply ih (refill s x.1 x.2)
    simp only [refill]
    split
    · omega
    · split <;> omega

def evaluate (s : Nat) (xs : List Day) (d : Day) := score s (xs ++ [d, d, d]) d

theorem correct (s : Nat) (bounded : s ≤ 3) (xs : List Day) (d : Day) :
    Correct s (schedule xs d) (evaluate s xs d) := by
  have same : schedule (xs ++ [d, d, d]) d = schedule xs d := by
    funext n
    induction xs generalizing n with
    | nil => match n with
      | 0 | 1 | 2 => rfl
      | n + 3 => simp [schedule]
    | cons x xs ih =>
      cases n with
      | zero => rfl
      | succ n => exact ih n
  rw [← same]
  exact sound _ _ _ (settles s bounded xs d)

def choices : List Day :=
  [false, true].flatMap fun w => [wait, one, two].map fun d => (d, w)

end Continuity.Pump.Cases

open Continuity.Pump Continuity.Pump.Cases

def main : IO Unit := do
  IO.println "start\tcommands\train\tviable\ttomorrow\tsettled\tsafe\tlive\tpreserved\ttimely"
  for s in [:4] do
    for a in choices do
      for b in choices do
        for c in choices do
          for d in choices do
            let r := evaluate s [a, b, c] d
            let amounts := String.join ([a,b,c,d].map fun x => toString x.1.amount)
            let rain := String.join ([a,b,c,d].map fun x => if x.2 then "1" else "0")
            let start := s!"{s}\t{amounts}\t{rain}\t{decide (0 < s)}\t{refill s a.1 a.2}"
            IO.println s!"{start}\t{r.finalLevel}\t{r.safe}\t{r.live}\t{r.preserved}\t{r.timely}"
