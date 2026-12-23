-- SPDX-License-Identifier: MPL-2.0

/- A host answers one relationship question at a time. We model the
   answer itself as its identity. A transport using a fingerprint must
   ensure distinct answers are distinguishable. -/
namespace Routes

inductive Role where
  | reference | member | cause | change
  deriving DecidableEq

structure Edge where
  source : Nat
  target : Nat
  role : Role
  deriving DecidableEq

inductive Step where
  | links | references | members | history | why
  deriving DecidableEq

def select (key : Nat) : Step → Edge → Bool
  | .links, e => e.source == key
  | .references, e => e.target == key
  | .members, e => e.source == key && e.role == .member
  | .history, e => e.target == key && e.role == .change
  | .why, e => e.source == key && e.role == .cause

-- The host supplies only existing, unmasked citations. Both participants
-- must be allowed to see both subjects before a link can appear.
def visible (reader delegate : Nat → Bool) (e : Edge) :=
  reader e.source && delegate e.source && reader e.target && delegate e.target

def answer (reader delegate : Nat → Bool) (edges : List Edge) (key : Nat) (step : Step) :=
  (edges.filter (visible reader delegate)).filter (select key step)

theorem bounded {r d : Nat → Bool} {edges : List Edge} {key : Nat} {s : Step} {e : Edge}
    (seen : e ∈ answer r d edges key s) :
    e ∈ edges ∧ r e.source ∧ d e.source ∧ r e.target ∧ d e.target := by
  have h := (List.mem_filter.mp seen).1
  simpa [visible, and_assoc] using (List.mem_filter.mp h)

theorem privateRow (r d : Nat → Bool) (pre post : List Edge) (key : Nat) (s : Step)
    (e : Edge) (hidden : visible r d e = false) :
    answer r d (pre ++ e :: post) key s = answer r d (pre ++ post) key s := by
  simp [answer, List.filter_append, hidden]

theorem evidence {r d : Nat → Bool} {edges : List Edge} {key : Nat} {e : Edge}
    (hit : e ∈ answer r d edges key .why) :
    e.source = key ∧ e.role = .cause := by
  simpa [select] using (List.mem_filter.mp hit).2

theorem change {r d : Nat → Bool} {edges : List Edge} {key : Nat} {e : Edge}
    (hit : e ∈ answer r d edges key .history) :
    e.target = key ∧ e.role = .change := by
  simpa [select] using (List.mem_filter.mp hit).2

-- An old continuation can only select a suffix of the current answer.
-- No hidden row enters the comparison, including the continuation hint.
def resume (previous now : List Edge) (offset count : Nat) : Option (List Edge × Bool) :=
  if previous = now ∧ offset < now.length then
    some ((now.drop offset).take count, decide (offset + count < now.length))
  else none

theorem cannotMix (previous now : List Edge) (offset count : Nat)
    (different : previous ≠ now) : resume previous now offset count = none := by
  simp [resume, different]

theorem exactContinuation (previous now : List Edge) (offset count : Nat)
    (rows : List Edge) (more : Bool)
    (accepted : resume previous now offset count = some (rows, more)) :
    previous = now ∧ rows ++ (now.drop offset).drop count = now.drop offset ∧
      (more = true ↔ (now.drop offset).drop count ≠ []) := by
  unfold resume at accepted
  split at accepted
  · next good =>
    simp only [Option.some.injEq, Prod.mk.injEq] at accepted
    obtain ⟨rfl, rfl⟩ := accepted
    refine ⟨good.1, List.take_append_drop _ _, ?_⟩
    simp
  · contradiction

end Routes

namespace Routes

/- A reader can hand a position to another reader. The receiving node
   recomputes visibility with the current grants and compares the entire
   question, including the direction. The fingerprint abstraction in
   this model is exact equality of the question and disclosed rows. -/
def continueAt (prior key : Nat) (oldDir dir : Step) (before now : List Edge)
    (offset count : Nat) : Option (List Edge × Bool) :=
  if prior = key ∧ oldDir = dir ∧ 0 < offset ∧ 0 < count ∧ count ≤ 128 then
    resume before now offset count
  else none

theorem stillDisclosed {prior key : Nat} {oldDir dir : Step} {before all rows : List Edge}
    {reader delegate : Nat → Bool} {offset count : Nat} {more : Bool} {e : Edge}
    (accepted : continueAt prior key oldDir dir before
      (answer reader delegate all key dir) offset count = some (rows, more))
    (hit : e ∈ rows) :
    prior = key ∧ oldDir = dir ∧ rows.length ≤ 128 ∧
    e ∈ all ∧ reader e.source ∧ delegate e.source ∧ reader e.target ∧ delegate e.target := by
  unfold continueAt at accepted
  split at accepted
  · next same =>
    unfold resume at accepted
    split at accepted
    · simp only [Option.some.injEq, Prod.mk.injEq] at accepted
      obtain ⟨rfl, rfl⟩ := accepted
      exact ⟨same.1, same.2.1, Nat.le_trans (List.length_take_le ..) same.2.2.2.2,
        bounded (List.mem_of_mem_drop (List.mem_of_mem_take hit))⟩
    · contradiction
  · contradiction

end Routes
