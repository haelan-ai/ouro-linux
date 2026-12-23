-- SPDX-License-Identifier: MPL-2.0

/- A conversation reserves positions in a model. Fit is a measurement
   supplied by the backend. Zero is the sentinel for “nothing fits”.
   Assume a smaller positive window never costs more than a larger one.
   This models the search in transformer/src/context.rs independently
   of the device's reported memory or the accuracy of its cache estimate. -/
namespace Context

def search (fits : Nat → Bool) (lo hi : Nat) : Nat :=
  if h : lo < hi then
    let mid := lo + (hi - lo + 1) / 2
    if fits mid then search fits mid hi
    else search fits lo (mid - 1)
  else lo
termination_by hi - lo
decreasing_by all_goals omega

def MonotoneCost (fits : Nat → Bool) : Prop :=
  ∀ a b, a ≤ b → fits b = true → fits a = true

theorem greatest (fits : Nat → Bool) (mono : MonotoneCost fits)
    (lo hi : Nat) (ordered : lo ≤ hi) (base : fits lo = true) :
    let n := search fits lo hi
    fits n = true ∧ n ≤ hi ∧ ∀ k, k ≤ hi → fits k = true → k ≤ n := by
  induction lo, hi using search.induct fits with
  | case1 lo hi h mid yes ih =>
    rw [search, dite_eq_left h]
    dsimp only
    rw [ite_eq_left yes]
    exact ih (by unfold mid; omega) yes
  | case2 lo hi h mid no ih =>
    rw [search, dite_eq_left h]
    dsimp only
    rw [ite_eq_right no]
    obtain ⟨ok, bound, biggest⟩ := ih (by unfold mid; omega) base
    refine ⟨ok, Nat.le_trans bound (by unfold mid; omega), ?_⟩
    intro k _ valid
    apply biggest k _ valid
    have : k < mid := Nat.lt_of_not_ge (fun le => no (mono mid k le valid))
    omega
  | case3 lo hi h =>
    rw [search, dite_eq_right h]
    exact ⟨base, ordered, fun k below _ => by omega⟩

def select (request : Option Nat) (limit : Nat) : Option Nat :=
  let n := request.getD limit
  if 0 < n ∧ n ≤ limit then some n else none

theorem exactRequest {requested limit n : Nat}
    (ok : select (some requested) limit = some n) :
    n = requested ∧ 0 < n ∧ n ≤ limit := by
  simp [select] at ok
  omega

theorem automatic {fits : Nat → Bool} (mono : MonotoneCost fits)
    (zero : fits 0 = true) (model kernel n : Nat)
    (ok : select none (search fits 0 (min model kernel)) = some n) :
    0 < n ∧ n ≤ model ∧ n ≤ kernel ∧ fits n = true ∧
    ∀ k, k ≤ model → k ≤ kernel → fits k = true → k ≤ n := by
  obtain ⟨valid, bound, largest⟩ := greatest fits mono 0 (min model kernel) (Nat.zero_le _) zero
  simp [select] at ok
  obtain ⟨pos, eq⟩ := ok
  subst n
  exact ⟨pos, by omega, by omega, valid, fun k m g => largest k (by omega)⟩

-- Division by the seat count must round down, even at a block edge.
theorem seatsTogether (bytes seats perSeat : Nat) (positive : 0 < seats)
    (checked : perSeat ≤ bytes / seats) : perSeat * seats ≤ bytes :=
  (Nat.le_div_iff_mul_le positive).mp checked

#print axioms greatest
#print axioms exactRequest
#print axioms automatic
#print axioms seatsTogether

/- A recurrent sequence cannot rewind by merely truncating its keys.
   Model the state including the last logits, for any deterministic
   successful step. Device errors discard the selected state instead. -/
section Replay
variable {State Token : Type} (step : State → Token → State) (initial : State)

def feed (held : List Token) (cached : State) (start : Nat) (input : List Token) : State :=
  let base := if start = held.length then cached else (held.take start).foldl step initial
  input.foldl step base

theorem feedFromPrefix (held input : List Token) (start : Nat) (cached : State)
    (correct : cached = held.foldl step initial) :
    feed step initial held cached start input =
      (held.take start ++ input).foldl step initial := by
  rw [List.foldl_append]
  unfold feed
  by_cases h : start = held.length
  · simp [h, correct]
  · simp [h]

theorem rewindForgetsSuffix (kept left right input : List Token) :
    feed step initial (kept ++ left) ((kept ++ left).foldl step initial) kept.length input =
    feed step initial (kept ++ right) ((kept ++ right).foldl step initial) kept.length input := by
  rw [feedFromPrefix _ _ _ _ _ _ rfl, feedFromPrefix _ _ _ _ _ _ rfl]
  simp

theorem discardOnlyFailedSeat (seats : Nat → Option State) (failed other : Nat)
    (different : other ≠ failed) :
    let after := fun i => if i = failed then none else seats i
    after failed = none ∧ after other = seats other := by
  simp [different]
end Replay

#print axioms feedFromPrefix
#print axioms rewindForgetsSuffix
#print axioms discardOnlyFailedSeat
end Context
