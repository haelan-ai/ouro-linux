-- SPDX-License-Identifier: MPL-2.0

/- One writable address in one engine. The Ring supplies the decision
   about the caller, exact address, writer, route and payload. The model
   follows what happens after those checks. Ticks and versions are natural
   numbers. Rust additionally refuses overflow. -/
namespace Lifecycle

structure State where
  value : Option Nat := none
  version : Nat := 0
  now : Nat := 0
  deadline : Option Nat := none
  withdrawn : Bool := false
  holders : List Nat := []

structure Access where
  actor : Nat := 0
  track : Bool := false
  write : Bool := false
  remove : Bool := false
  finalize : Bool := false
  clock : Bool := false

structure Schema where
  versioned : Bool := false
  lifetime : Option Nat := none

inductive Action where
  | create (value : Nat)
  | replace (version value : Nat)
  | report (value : Nat)
  | hold (version : Nat)
  | withdraw (version : Nat)
  | finish (version : Nat)
  | remove (version : Nat)
  | advance (tick : Nat)

structure Request where
  byActor : Access
  action : Action

def fresh (s : State) : Bool :=
  s.deadline.all (s.now < ·)

def live (s : State) : Bool :=
  s.value.isSome && !s.withdrawn && fresh s

def matchesVersion (s : State) (a : Access) (v : Nat) : Bool :=
  a.track && s.value.isSome && s.version == v

def admit (schema : Schema) (s : State) (r : Request) : Bool :=
  let a := r.byActor
  match r.action with
  | .create _ => a.write && a.track && s.value.isNone
  | .replace v _ => a.write && !s.withdrawn && matchesVersion s a v
  | .report _ => a.write && !schema.versioned && !s.withdrawn
  | .hold v => a.finalize && matchesVersion s a v && live s && !s.holders.contains a.actor
  | .withdraw v => a.write && a.remove && matchesVersion s a v && !s.withdrawn
  | .finish v => a.finalize && matchesVersion s a v && s.withdrawn && s.holders.contains a.actor
  | .remove v => a.write && a.remove && matchesVersion s a v && s.withdrawn && s.holders.isEmpty
  | .advance t => a.clock && decide (s.now < t)

private def install (schema : Schema) (s : State) (r : Request) : State :=
  match r.action with
  | .create n | .replace _ n | .report n =>
    { s with value := some n, version := s.version + 1,
             deadline := schema.lifetime.map (s.now + ·) }
  | .hold _ => { s with holders := r.byActor.actor :: s.holders, version := s.version + 1 }
  | .withdraw _ => { s with withdrawn := true, version := s.version + 1 }
  | .finish _ => { s with holders := s.holders.erase r.byActor.actor, version := s.version + 1 }
  | .remove _ => { version := s.version, now := s.now }
  | .advance t => { s with now := t }

def step (schema : Schema) (s : State) (r : Request) : State :=
  if admit schema s r then install schema s r else s

variable (schema : Schema) (s : State) (r : Request) (a : Access) (v n : Nat)

theorem refused (no : admit schema s r = false) : step schema s r = s := by
  simp [step, no]

theorem protectedEdit (guarded : schema.versioned = true) :
    admit schema s ⟨a, .report n⟩ = false := by simp [admit, guarded]

theorem exactEdit (yes : admit schema s ⟨a, .replace v n⟩ = true) :
    a.write = true ∧ a.track = true ∧ s.version = v ∧ s.withdrawn = false := by
  simp [admit, matchesVersion] at yes
  exact ⟨yes.1.1, yes.2.1.1, yes.2.2, yes.1.2⟩

theorem monotone : s.version ≤ (step schema s r).version := by
  unfold step
  split
  · cases r with
    | mk actor action => cases action <;> simp [install]
  · exact Nat.le_refl _

theorem neverBack (rs : List Request) : s.version ≤ (rs.foldl (step schema) s).version := by
  induction rs generalizing s with
  | nil => exact Nat.le_refl _
  | cons head tail ih => exact Nat.le_trans (monotone schema s head) (ih _)

/-- A winning edit invalidates every competing copy, even across later
    removal and reuse of the same address. -/
theorem noReuse (yes : admit schema s ⟨a, .replace v n⟩ = true)
    (rs : List Request) (b : Access) (other : Nat) :
    admit schema (rs.foldl (step schema) (step schema s ⟨a, .replace v n⟩))
      ⟨b, .replace v other⟩ = false := by
  have old := (exactEdit schema s a v n yes).2.2.1
  have later := neverBack schema (step schema s ⟨a, .replace v n⟩) rs
  have changed : (step schema s ⟨a, .replace v n⟩).version = s.version + 1 := by
    simp [step, yes, install]
  cases h : admit schema _ ⟨b, .replace v other⟩ with
  | false => rfl
  | true =>
    have reused := (exactEdit schema _ b v other h).2.2.1
    omega

theorem withdrawal (yes : admit schema s ⟨a, .withdraw v⟩ = true) :
    live (step schema s ⟨a, .withdraw v⟩) = false ∧
    (step schema s ⟨a, .withdraw v⟩).holders = s.holders := by
  simp [live, step, yes, install]

theorem removal (yes : admit schema s ⟨a, .remove v⟩ = true) :
    a.write = true ∧ a.remove = true ∧ s.withdrawn = true ∧ s.holders = [] ∧
    (step schema s ⟨a, .remove v⟩).value = none := by
  have gone : (step schema s ⟨a, .remove v⟩).value = none := by simp [step, yes, install]
  simp [admit] at yes
  exact ⟨yes.1.1.1.1, yes.1.1.1.2, yes.1.2, yes.2, gone⟩

/-- After removal the address may stay vacant or receive a strictly newer
    record. No combination of later successful and refused operations can
    restore the removed revision. -/
theorem afterRemoval (yes : admit schema s ⟨a, .remove v⟩ = true) (rs : List Request) :
    let last := rs.foldl (step schema) (step schema s ⟨a, .remove v⟩)
    last.value = none ∨ s.version < last.version := by
  have preserve : ∀ (t : State) (qs : List Request), s.version ≤ t.version →
      (t.value = none ∨ s.version < t.version) →
      (qs.foldl (step schema) t).value = none ∨ s.version < (qs.foldl (step schema) t).version := by
    intro t qs
    induction qs generalizing t with
    | nil => exact fun _ h => h
    | cons head tail ih =>
      intro bound h
      apply ih (step schema t head) (Nat.le_trans bound (monotone schema t head))
      unfold step
      split
      · cases head with
        | mk who action =>
          have later : s.version < t.version + 1 := Nat.lt_succ_of_le bound
          cases action <;> simp [install, later, h]
      · exact h
  apply preserve
  · exact monotone schema s _
  · exact Or.inl (removal schema s a v yes).2.2.2.2

/-- A cleanup obligation survives every step except the responsible
    participant's own admitted completion. -/
theorem stillHeld (p : Nat) (held : p ∈ s.holders)
    (no : ∀ t, r.action = .finish t → r.byActor.actor = p → admit schema s r = false) :
    p ∈ (step schema s r).holders := by
  unfold step
  split
  · rename_i accepted
    cases r with
    | mk who action =>
      cases action <;> simp [install, held] at no ⊢
      · rename_i t
        have different : p ≠ who.actor := by
          intro same
          have bad := no same.symm
          simp [accepted] at bad
        exact (List.mem_erase_of_ne different).mpr held
      · have empty := (removal schema s who _ accepted).2.2.2.1
        simp [empty] at held
  · exact held

theorem noSkipping (p : Nat) (held : p ∈ s.holders) (rs : List Request)
    (no : ∀ q ∈ rs, ∀ t, q.action = .finish t → q.byActor.actor ≠ p) :
    admit schema (rs.foldl (step schema) s) ⟨a, .remove v⟩ = false := by
  induction rs generalizing s with
  | nil =>
    cases h : admit schema s ⟨a, .remove v⟩ with
    | false => exact h
    | true => simp [(removal schema s a v h).2.2.2.1] at held
  | cons head tail ih =>
    have next := stillHeld schema s head p held (fun t h e =>
      False.elim (no head (by simp) t h e))
    exact ih _ next (fun q mem => no q (List.mem_cons_of_mem _ mem))

theorem timeMovesForward : s.now ≤ (step schema s r).now := by
  unfold step
  split
  · rename_i yes
    cases r with
    | mk who action =>
      cases action <;> simp [install]
      simp [admit] at yes
      exact Nat.le_of_lt yes.2
  · exact Nat.le_refl _

theorem expiry (endTick : Nat) (deadline : s.deadline = some endTick)
    (elapsed : endTick ≤ s.now) : live s = false := by
  simp [live, fresh, deadline, Nat.not_lt.mpr elapsed]

/-- Journal order is newest first in the model. Refusal is also an event. -/
def submit (d : State × List (Request × Bool)) (q : Request) :=
  (step schema d.1 q, (q, admit schema d.1 q) :: d.2)

theorem traceSurvives (history : List (Request × Bool)) (rs : List Request) :
    ∃ events, (rs.foldl (submit schema) (s, history)).2 = events ++ history := by
  induction rs generalizing s history with
  | nil => exact ⟨[], rfl⟩
  | cons head tail ih =>
    obtain ⟨events, h⟩ := ih (step schema s head) ((head, admit schema s head) :: history)
    exact ⟨events ++ [(head, admit schema s head)], by simpa [submit] using h⟩

end Lifecycle
