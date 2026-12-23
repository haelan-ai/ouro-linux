-- SPDX-License-Identifier: MPL-2.0

/- A source identifies one field of one record in one engine and its
   admitted unit. The host supplies monotonic nanoseconds and explicit
   gaps. The journal supplies the immediately preceding event for this
   record only if its credential chain matches. -/
namespace Rate

structure Point where
  source : Nat
  time : Nat
  value : Nat
  event : Nat
  previous : Option Nat
  deriving DecidableEq

def continuous (gap : Nat) (a b : Point) : Bool :=
  a.source == b.source && b.previous == some a.event && decide (a.event < b.event) &&
  decide (a.time < b.time) &&
  decide (b.time - a.time < gap) && decide (a.value ≤ b.value)

def scan (gap : Nat) (last : Point) : List (Option Point) → Option Point
  | [] => some last
  | none :: _ => none
  | some b :: rest => if continuous gap last b then scan gap b rest else none

def rounded (events elapsed : Nat) := (events * 1000000000 + elapsed / 2) / elapsed

def rate (gap : Nat) : List (Option Point) → Option Nat
  | some a :: rest => do
    let b ← scan gap a rest
    if b.time ≤ a.time then none else
      let result := rounded (b.value - a.value) (b.time - a.time)
      if result < 2^64 then some result else none
  | _ => none

inductive Window (gap : Nat) : Point → List (Option Point) → Point → Prop where
  | single (a : Point) : Window gap a [] a
  | step {a b endPoint : Point} {rest : List (Option Point)} :
    a.source = b.source → b.previous = some a.event → a.event < b.event →
    a.time < b.time → b.time - a.time < gap → a.value ≤ b.value →
    Window gap b rest endPoint → Window gap a (some b :: rest) endPoint

/-- Every adjacent pair is checked. A later recovery cannot hide an
    observed reset, a missing sample, a source change or a clock reversal. -/
theorem exactWindow {gap : Nat} {first last : Point} {rest : List (Option Point)} :
    scan gap first rest = some last ↔ Window gap first rest last := by
  constructor
  · intro accepted
    induction rest generalizing first with
    | nil =>
      simp [scan] at accepted
      subst last
      exact .single _
    | cons p rest ih =>
      cases p with
      | none => contradiction
      | some b =>
        rw [scan] at accepted
        split at accepted
        · rename_i ok
          simp [continuous] at ok
          exact .step ok.1.1.1.1.1 ok.1.1.1.1.2 ok.1.1.1.2 ok.1.1.2 ok.1.2 ok.2 (ih accepted)
        · contradiction
  · intro window
    induction window with
    | single => rfl
    | step same prev index time small count _ ih =>
      simp [scan, continuous, same, prev, index, time, small, count, ih]

theorem bounded {gap result : Nat} {first : Point} {rest : List (Option Point)}
    (accepted : rate gap (some first :: rest) = some result) :
    result < 2^64 ∧ ∃ last, Window gap first rest last ∧ first.time < last.time ∧
      result = rounded (last.value - first.value) (last.time - first.time) := by
  cases h : scan gap first rest with
  | none => simp [rate, h] at accepted
  | some last =>
    simp [rate, h] at accepted
    obtain ⟨lt, bound, eq⟩ := accepted
    subst result
    exact ⟨bound, last, exactWindow.mp h, lt, rfl⟩

end Rate
