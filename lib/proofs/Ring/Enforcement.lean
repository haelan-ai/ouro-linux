-- SPDX-License-Identifier: MPL-2.0

/- One live address in an exclusive collection. The host supplies the
   current enrollment for this writer, the complete delegation chain and
   the grant and schema checks for this address. Revisions have room to
   advance. The reader asks for one ordinary field. -/
namespace Enforcement

def permits {α : Type} (chain : List α) (granted : α → Bool) : Bool :=
  !chain.isEmpty && chain.all granted

theorem eachParticipant {α : Type} (chain : List α) (granted : α → Bool) :
    permits chain granted = true ↔ chain ≠ [] ∧ ∀ p ∈ chain, granted p = true := by
  cases chain <;> simp [permits]

inductive Route where
  | ordinary | managed | intake
  deriving DecidableEq

structure State where
  enrolled : Option Nat
  claim : Option (Nat × Nat)
  route : Route
  granted : Nat → Bool
  schema : Nat → Bool
  revision : Nat
  value : Nat

-- A writer is identified by its enrollment serial. The claim pairs
-- that serial with the generation of this particular acquisition.
structure Call where
  writer : Nat
  generation : Nat
  delegates : List Nat

structure Report where
  value : Nat
  expected : Nat
  cause : Nat
  label : Nat

def authorized (s : State) (c : Call) : Bool :=
  decide (s.enrolled = some c.writer) &&
  decide (s.claim = some (c.writer, c.generation)) &&
  decide (s.route = .ordinary) &&
  permits (c.delegates ++ [c.writer]) s.granted

theorem authority (s : State) (c : Call) :
    authorized s c = true ↔
    s.enrolled = some c.writer ∧ s.claim = some (c.writer, c.generation) ∧
    s.route = .ordinary ∧ ∀ p ∈ c.delegates ++ [c.writer], s.granted p = true := by
  simp [authorized, eachParticipant, and_assoc]

inductive Decision where
  | denied | invalid | conflict | accepted
  deriving DecidableEq

def judge (s : State) (c : Call) (r : Report) : Decision :=
  if authorized s c then
    if s.schema r.value then
      if s.revision = r.expected then .accepted else .conflict
    else .invalid
  else .denied

def step (s : State) (c : Call) (r : Report) : State :=
  if judge s c r = .accepted then
    { s with value := r.value, revision := s.revision + 1 }
  else s

theorem acceptance (s : State) (c : Call) (r : Report) :
    judge s c r = .accepted ↔
    authorized s c = true ∧ s.schema r.value = true ∧ s.revision = r.expected := by
  unfold judge
  repeat' split
  all_goals simp_all

theorem unauthorized (s : State) (c : Call) (r : Report) (no : authorized s c = false) :
    judge s c r = .denied ∧ step s c r = s := by
  simp [step, judge, no]

theorem wrongWriter (s : State) (c : Call) (r : Report)
    (no : s.enrolled ≠ some c.writer ∨ s.claim ≠ some (c.writer, c.generation)) :
    judge s c r = .denied ∧ step s c r = s := by
  apply unauthorized
  rcases no with h | h <;> simp [authorized, h]

theorem wrongRoute (s : State) (c : Call) (r : Report) (no : s.route ≠ .ordinary) :
    judge s c r = .denied ∧ step s c r = s := by
  apply unauthorized
  simp [authorized, no]

theorem missingGrant (s : State) (c : Call) (r : Report) (p : Nat)
    (member : p ∈ c.delegates ++ [c.writer]) (no : s.granted p = false) :
    judge s c r = .denied ∧ step s c r = s := by
  apply unauthorized
  apply Bool.eq_false_iff.mpr
  intro ok
  have yes := ((authority s c).mp ok).2.2.2 p member
  simp [no] at yes

-- Even the reason for refusal cannot distinguish two private layouts
-- or revisions when the caller lacks authority.
theorem hidden (s : State) (c : Call) (r other : Report) (no : authorized s c = false)
    (schema : Nat → Bool) (revision : Nat) :
    judge s c r = judge { s with schema, revision } c other := by
  rw [(unauthorized s c r no).1]
  exact (unauthorized { s with schema, revision } c other no).1.symm

theorem labels (s : State) (c : Call) (r : Report) (cause label : Nat) :
    judge s c { r with cause, label } = judge s c r ∧
    step s c { r with cause, label } = step s c r := ⟨rfl, rfl⟩

theorem invalidShape (s : State) (c : Call) (r : Report) (bad : s.schema r.value = false) :
    step s c r = s := by simp [step, acceptance, bad]

theorem stale (s : State) (c : Call) (r : Report) (changed : s.revision ≠ r.expected) :
    step s c r = s := by simp [step, acceptance, changed]

theorem installs (s : State) (c : Call) (r : Report) (yes : authorized s c = true)
    (valid : s.schema r.value = true) (current : s.revision = r.expected) :
    judge s c r = .accepted ∧
    step s c r = { s with value := r.value, revision := s.revision + 1 } := by
  simp [step, acceptance, yes, valid, current]

def project (s : State) (see inspect : Bool) : Option Nat :=
  if see && inspect then some s.value else none

theorem disclosed (s : State) (see inspect : Bool) (value : Nat) :
    project s see inspect = some value ↔
    see = true ∧ inspect = true ∧ s.value = value := by simp [project, and_assoc]

end Enforcement
