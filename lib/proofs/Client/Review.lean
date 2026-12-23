-- SPDX-License-Identifier: MPL-2.0

import Engine.Admission

/- A preview can wait while another person edits a record. Its authority
   lasts for one decision about that particular change. The host supplies
   authenticated session identities, immutable bodies, and distinct revision
   identifiers for changes to claims, settings, questions and answers. -/
namespace Review

inductive Document where
  | setting (address body : Nat)
  | clear (scope : Nat)
  deriving DecidableEq

structure Plan where
  target : Nat
  parent : Nat
  documents : List Document
  deriving DecidableEq

/-- The receiving end checks the original parent under its admission lock.
    Equality here means equality of the configuration visible to the editor. -/
def submit (p : Plan) (destination current : Nat) (permitted : Bool) : Option (List Document) :=
  if p.target = destination ∧ p.parent = current ∧ permitted = true then some p.documents else none

theorem exactSubmission (p : Plan) (t c : Nat) (ok : Bool) (sent : List Document) :
    submit p t c ok = some sent ↔
      p.target = t ∧ p.parent = c ∧ ok = true ∧ p.documents = sent := by
  simp [submit, and_assoc]

/-- Substituting a later parent makes an obsolete approval look current. -/
example :
    let p : Plan := ⟨1, 1400, [.setting 0 1500]⟩
    submit p 1 1300 true = none ∧
    submit { p with parent := 1300 } 1 1300 true = some p.documents := by decide

/-- A successful lookup consumes the entry under one lock. A canceled
    review is consumed in exactly the same way. -/
abbrev Table := Nat → Option Plan

def take (pending : Table) (id : Nat) : Option Plan × Table :=
  (pending id, fun k => if k = id then none else pending k)

theorem consumed (pending : Table) (id : Nat) :
    (take (take pending id).2 id).1 = none := by simp [take]

theorem isolated (pending : Table) (id other : Nat) (different : other ≠ id) :
    (take (take pending id).2 other).1 = pending other := by simp [take, different]

/-- The counter never wraps. An exhausted host refuses to issue an ID. -/
def issue (pending : Table) (last : Nat) (p : Plan) : Table :=
  fun k => if k = last + 1 then some p else pending k

theorem neverReassigned (pending : Table) (last old : Nat) (p : Plan) (used : old ≤ last) :
    issue pending last p old = pending old := by
  simp [issue, show old ≠ last + 1 by omega]

/-- The proposal address distinguishes simultaneous questions in one
    namespace. The submitted document includes its destination. -/
structure Question where
  key : Nat
  document : Document
  proposalRevision : Nat
  verdictRevision : Nat
  deriving DecidableEq

structure Answer where
  question : Question
  accepts : Bool
  deriving DecidableEq

abbrev Evidence := Nat → Option Answer

/-- Absence, changed contents, a replaced revision and a negative answer
    each prevent the corresponding vote from qualifying. -/
def vote (now : Evidence) (q : Question) : Intake.Vote :=
  ⟨q.key, decide (now q.key = some ⟨q, true⟩), (now q.key).isSome⟩

def finish (batch : List Question) (before current : Nat) (now : Evidence) :
    Option (List Document) :=
  if Intake.ready (batch.map (vote now)) before current then
    some (batch.map Question.document)
  else none

/-- Success both identifies the entire batch and exhibits the exact
    affirmative answer at each key. A set of unassociated yes votes
    cannot establish this theorem. -/
theorem correspondence (batch : List Question) (before current : Nat)
    (now : Evidence) (installed : List Document)
    (success : finish batch before current now = some installed) :
    installed = batch.map Question.document ∧ before = current ∧
    (batch.map Question.key).Nodup ∧
    ∀ q ∈ batch, now q.key = some ⟨q, true⟩ := by
  unfold finish at success
  split at success
  · next h =>
      simp only [Intake.ready, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at h
      refine ⟨(Option.some.inj success).symm, h.1.1.1, ?_, ?_⟩
      · simpa [List.map_map, Function.comp_def, vote] using h.1.2
      · intro q member
        have ok := List.all_eq_true.mp h.2 (vote now q) (List.mem_map_of_mem member)
        exact of_decide_eq_true (Bool.and_eq_true_iff.mp ok).2
  · contradiction

theorem noSubstitution (batch : List Question) (before current : Nat) (now : Evidence)
    (q : Question) (member : q ∈ batch) (changed : now q.key ≠ some ⟨q, true⟩) :
    finish batch before current now = none := by
  cases h : finish batch before current now with
  | none => rfl
  | some result => exact (changed ((correspondence _ _ _ _ _ h).2.2.2 q member)).elim

/-- Completeness guards against an implementation that always refuses. -/
theorem unchanged (batch : List Question) (rev : Nat) (now : Evidence)
    (nonempty : batch ≠ []) (unique : (batch.map Question.key).Nodup)
    (accepted : ∀ q ∈ batch, now q.key = some ⟨q, true⟩) :
    finish batch rev rev now = some (batch.map Question.document) := by
  have ready : Intake.ready (batch.map (vote now)) rev rev = true := by
    simp [Intake.ready, nonempty, List.map_map, Function.comp_def, vote, unique, List.all_eq_true]
    intro q member
    simp [accepted q member]
  simp [finish, ready]

end Review
