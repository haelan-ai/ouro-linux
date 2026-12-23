-- SPDX-License-Identifier: MPL-2.0

/- One address within one running system. The host has verified the
   writer, granted cleanup and supplied a complete value. The number
   survives removal. Cleanup labels and authenticated actors are different
   coordinates. A withdrawal here includes the request to remove when clear. -/
namespace Mutation

structure State where
  version : Nat := 0
  present : Bool := false
  frozen : Bool := false
  holders : List (Nat × Nat) := []

inductive Operation where
  | create
  | edit (v : Nat)
  | hold (v label actor : Nat)
  | withdraw (v : Nat)
  | finish (v label actor : Nat)

def matchesVersion (s : State) (v : Nat) := s.present && s.version == v

def candidate (s : State) : Operation → Option State
  | .create =>
    if s.present then none else some { version := s.version + 1, present := true }
  | .edit v =>
    if matchesVersion s v && !s.frozen then some { s with version := s.version + 1 } else none
  | .hold v label actor =>
    if matchesVersion s v && !s.frozen && !(s.holders.any (·.1 == label)) then
      some { s with version := s.version + 1, holders := (label, actor) :: s.holders }
    else none
  | .withdraw v =>
    if matchesVersion s v && !s.frozen then
      if s.holders.isEmpty then some { version := s.version }
      else some { s with version := s.version + 1, frozen := true }
    else none
  | .finish v label actor =>
    if matchesVersion s v && s.frozen && s.holders.contains (label, actor) then
      let left := s.holders.erase (label, actor)
      if left.isEmpty then some { version := s.version + 1 }
      else some { s with version := s.version + 1, holders := left }
    else none

def step (s : State) (op : Operation) : State := (candidate s op).getD s

theorem refusal (s : State) (op : Operation) (no : candidate s op = none) :
    step s op = s := by simp [step, no]

theorem frozen (s : State) (v : Nat) (h : s.frozen = true) :
    candidate s (.edit v) = none := by simp [candidate, h]

theorem completion {s t : State} {v label actor : Nat}
    (ok : candidate s (.finish v label actor) = some t) :
    s.present = true ∧ s.version = v ∧ s.frozen = true ∧ (label,actor) ∈ s.holders := by
  simp [candidate, matchesVersion, and_assoc] at ok
  exact ⟨ok.1, ok.2.1, ok.2.2.1, ok.2.2.2.1⟩

theorem cannotFinishForAnother {s : State} {v label actor : Nat}
    (other : (label,actor) ∉ s.holders) :
    step s (.finish v label actor) = s := by
  apply refusal
  cases eq : candidate s (.finish v label actor) with
  | none => rfl
  | some t => exact False.elim (other (completion eq).2.2.2)

/-- Even withdrawal on disconnect must preserve every outstanding duty. -/
theorem waitForHolders {s t : State} {v : Nat}
    (busy : s.holders ≠ []) (ok : candidate s (.withdraw v) = some t) :
    t.present = true ∧ t.frozen = true ∧ t.holders = s.holders := by
  simp [candidate, busy, matchesVersion] at ok
  obtain ⟨eligible, rfl⟩ := ok
  exact ⟨eligible.1.1, rfl, rfl⟩

theorem lastHolder {s t : State} {v label actor : Nat}
    (ok : candidate s (.finish v label actor) = some t) (gone : t.present = false) :
    s.holders.erase (label, actor) = [] := by
  have present := (completion ok).1
  simp only [candidate] at ok
  split at ok
  · split at ok
    · simpa only [List.isEmpty_iff] using (by assumption : (s.holders.erase (label,actor)).isEmpty = true)
    · cases ok
      simp [present] at gone
  · contradiction

/-- A retired revision is a permanent lower bound. A later occupant
    must be strictly newer, through any mixture of edits and refusals. -/
def retired (old : Nat) (s : State) : Prop :=
  old < s.version ∨ (old = s.version ∧ s.present = false)

theorem preserve {old : Nat} {s : State} (past : retired old s) (op : Operation) :
    retired old (step s op) := by
  have bound : old ≤ s.version := past.elim Nat.le_of_lt (fun h => Nat.le_of_eq h.1)
  have newer := Nat.lt_succ_of_le bound
  have absent : retired old { version := s.version } :=
    past.imp id (fun h => ⟨h.1, rfl⟩)
  cases op <;> simp only [step, candidate] <;> split <;>
    simp_all only [Option.getD_some, Option.getD_none, retired, true_or] <;>
    split <;> simp_all

theorem staleForever {old : Nat} {s : State} (past : retired old s)
    (future : List Operation) : candidate (future.foldl step s) (.edit old) = none := by
  induction future generalizing s with
  | nil =>
    rcases past with lt | ⟨_, gone⟩
    · simp [candidate, matchesVersion, Nat.ne_of_gt lt]
    · simp [candidate, matchesVersion, gone]
  | cons op ops ih => exact ih (preserve past op)

end Mutation
