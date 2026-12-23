-- SPDX-License-Identifier: MPL-2.0

/- A declaration is data. The host binds the exact approved declaration
to a current grant and supplies the observations, clock, and receipt.
One evaluation considers one subject and at most one request. -/

namespace Meaning

structure Source where
  field : String
  writer : String
  deriving DecidableEq

inductive Choice where
  | direct (operation : String)
  | byContext (source : Source) (cases : List (String × String))
  deriving DecidableEq

structure Rule where
  version : String
  signal : Source
  trigger : String
  choice : Choice
  recovery : String
  window : Nat
  deriving DecidableEq

structure Fact where
  source : Source
  subject : String
  value : String
  tick : Nat

structure Grant where
  approved : Rule
  actor : String
  subject : String
  operations : List String

structure Input where
  actor : String
  subject : String
  now : Nat
  reading : Option Fact
  context : Option Fact
  grant : Option Grant

def independent (i : Input) (s : Source) (f : Fact) : Prop :=
  f.source = s ∧ f.subject = i.subject ∧ f.source.writer ≠ i.actor

instance (i : Input) (s : Source) (f : Fact) : Decidable (independent i s f) := by
  unfold independent
  infer_instance

def current (i : Input) (s : Source) (evidence : Option Fact) : Option String :=
  match evidence with
  | none => none
  | some f => if independent i s f ∧ f.tick = i.now then some f.value else none

def choose (i : Input) : Choice → Option String
  | .direct op => some op
  | .byContext s branches => do
    let value ← current i s i.context
    (branches.find? (fun row => row.1 == value)).map Prod.snd

def decideRequest (r : Rule) (i : Input) : Option String := do
  if current i r.signal i.reading ≠ some r.trigger then none else
    let op ← choose i r.choice
    let g ← i.grant
    if g.approved = r ∧ g.actor = i.actor ∧ g.subject = i.subject ∧ op ∈ g.operations
      then some op else none

theorem admission_iff (r : Rule) (i : Input) (op : String) :
    decideRequest r i = some op ↔
      current i r.signal i.reading = some r.trigger ∧ choose i r.choice = some op ∧
      ∃ g, i.grant = some g ∧ g.approved = r ∧ g.actor = i.actor ∧
        g.subject = i.subject ∧ op ∈ g.operations := by
  unfold decideRequest
  cases choose i r.choice <;> cases i.grant <;> simp
  intro _
  constructor
  · rintro ⟨h, rfl⟩
    exact ⟨rfl, h⟩
  · rintro ⟨rfl, h⟩
    exact ⟨h, rfl⟩

/-- Context for the right subject, time, and independent writer must
select this very operation. The grant alone cannot select a branch. -/
theorem requires_context (r : Rule) (i : Input) (op : String)
    (s : Source) (branches : List (String × String))
    (uses : r.choice = .byContext s branches)
    (admitted : decideRequest r i = some op) :
    ∃ f, i.context = some f ∧ independent i s f ∧ f.tick = i.now ∧
      (f.value, op) ∈ branches := by
  have selected := ((admission_iff r i op).mp admitted).2.1
  rw [uses] at selected
  cases h : i.context with
  | none => simp [choose, current, h] at selected
  | some f =>
    by_cases valid : independent i s f ∧ f.tick = i.now
    · refine ⟨f, rfl, valid.1, valid.2, ?_⟩
      cases found : branches.find? (fun row => row.1 == f.value) with
      | none => simp [choose, current, h, valid, found] at selected
      | some row =>
        have key : row.1 = f.value := by simpa using List.find?_some found
        have value : row.2 = op := by simpa [choose, current, h, valid, found] using selected
        rw [← key, ← value]
        exact List.mem_of_find?_eq_some found
    · simp [choose, current, h, valid] at selected

theorem missing_context (r : Rule) (i : Input) (s : Source)
    (branches : List (String × String)) (uses : r.choice = .byContext s branches)
    (missing : i.context = none) : decideRequest r i = none := by
  cases h : decideRequest r i with
  | none => rfl
  | some op =>
    obtain ⟨f, seen, _⟩ := requires_context r i op s branches uses h
    simp [missing] at seen

theorem no_grant (r : Rule) (i : Input) (absent : i.grant = none) :
    decideRequest r i = none := by
  cases h : decideRequest r i with
  | none => rfl
  | some op => simp [admission_iff, absent] at h

inductive Outcome where
  | unknown | recovered | persists
  deriving DecidableEq

/-- The host supplies a completion for this specific request. The
independent reading must arrive strictly after that completion. -/
def judge (r : Rule) (i : Input) (completion : Option Nat) (later : Option Fact) : Outcome :=
  match decideRequest r i, completion, later with
  | some _, some t, some f =>
    if independent i r.signal f ∧ i.now ≤ t ∧ t < f.tick ∧ f.tick - t ≤ r.window then
      if f.value = r.recovery then .recovered
      else if f.value = r.trigger then .persists else .unknown
    else .unknown
  | _, _, _ => .unknown

theorem recovery_needs_evidence (r : Rule) (i : Input) (done : Option Nat)
    (after : Option Fact) (reported : judge r i done after = .recovered) :
    ∃ op t f, decideRequest r i = some op ∧ done = some t ∧ after = some f ∧
      independent i r.signal f ∧ i.now ≤ t ∧ t < f.tick ∧
      f.tick - t ≤ r.window ∧ f.value = r.recovery := by
  cases request : decideRequest r i with
  | none => simp [judge, request] at reported
  | some op =>
    cases done with
    | none => simp [judge, request] at reported
    | some t =>
      cases after with
      | none => simp [judge, request] at reported
      | some f =>
        simp only [judge, request] at reported
        split at reported
        · rename_i valid
          refine ⟨op, t, f, rfl, rfl, rfl, valid.1, valid.2.1, valid.2.2.1, valid.2.2.2, ?_⟩
          split at reported
          · assumption
          · split at reported <;> contradiction
        · contradiction

end Meaning
