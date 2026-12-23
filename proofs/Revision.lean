-- SPDX-License-Identifier: MPL-2.0

import Foundation

/-! ## Piece 23. Changing a response within a grant

A grant lasts for one ordered history. The host authenticates the
participants and the whole signed decision, including the grant identity,
proposal number, and rule. It supplies the time and the observation.
A proposal is data. The existing grant decides who can approve it.
A replacement grant would begin a separate history. -/

namespace Revision
open Foundation

structure Grant where
  id : Nat
  owner : Nat
  caller : Nat
  target : Nat
  operation : Nat
  writer : Nat
  signal : Nat
  maxAge : Nat
  units : Nat

structure State where
  left : Nat
  serial : Nat := 0
  pending : Option Rule := none
  active : Option Rule := none
  revoked : Bool := false

inductive Event where
  | propose (caller : Nat) (rule : Rule)
  | approve (person grant serial : Nat) (rule : Rule)
  | revoke (person grant : Nat)
  | request (now : Nat) (q : Request)

def initial (g : Grant) : State := { left := g.units }

def contract (g : Grant) (s : State) : Contract :=
  ⟨g.caller, g.target, g.operation, g.writer, g.signal, g.maxAge, s.active.toList⟩

def permitted (g : Grant) (s : State) (person grant serial : Nat) (r : Rule) : Prop :=
  person = g.owner ∧ person ≠ g.caller ∧ grant = g.id ∧ serial = s.serial ∧
  s.pending = some r ∧ r.target = g.target ∧ r.operation = g.operation ∧
  0 < r.units ∧ r.units ≤ g.units

instance (g : Grant) (s : State) (p i n : Nat) (r : Rule) :
    Decidable (permitted g s p i n r) := by unfold permitted; infer_instance

/-- One event changes the state and emits zero or one admitted request. -/
def step (g : Grant) (s : State) (e : Event) : State × List Request :=
  if s.revoked then (s, []) else
  match e with
  | .propose caller r =>
    if caller = g.caller then
      ({s with pending := some r, serial := s.serial + 1}, [])
    else (s, [])
  | .approve p i n r =>
    if permitted g s p i n r then
      ({s with active := some r, pending := none}, [])
    else (s, [])
  | .revoke p i =>
    if p = g.owner ∧ i = g.id then
      ({s with revoked := true, pending := none, active := none}, [])
    else (s, [])
  | .request now q =>
    let result := Foundation.admit (contract g s) now s.left [q]
    ({s with left := result.2}, result.1)

/-- The grant stays fixed while the approved response can change. -/
def run (g : Grant) (s : State) : List Event → State × List Request
  | [] => (s, [])
  | e :: es =>
    let next := step g s e
    let rest := run g next.1 es
    (rest.1, next.2 ++ rest.2)

theorem proposal_is_inert (g : Grant) (s : State) (caller : Nat) (r : Rule) :
    let result := step g s (.propose caller r)
    result.1.active = s.active ∧ result.1.left = s.left ∧ result.2 = [] := by
  simp only [step]
  (repeat' split) <;> simp

/-- The previous state must contain the exact candidate. No decision
can use its own contents to change who is allowed to approve it. -/
theorem activation_requires_approval {g : Grant} {s : State} {e : Event} {r : Rule}
    (active : (step g s e).1.active = some r) (changed : s.active ≠ some r) :
    e = .approve g.owner g.id s.serial r ∧ g.owner ≠ g.caller ∧ s.pending = some r ∧
    r.target = g.target ∧ r.operation = g.operation ∧ 0 < r.units ∧ r.units ≤ g.units := by
  cases e <;> simp only [step] at active <;> (repeat' split at active) <;>
    first | exact (changed active).elim | contradiction | skip
  rename_i h
  simp only [Option.some.injEq] at active
  subst r
  obtain ⟨rfl, ne, rfl, rfl, pending, target, op, pos, bound⟩ := h
  exact ⟨rfl, ne, pending, target, op, pos, bound⟩

/-- An accepted decision cannot be applied twice without a new proposal. -/
theorem approval_consumed {g : Grant} {s : State} {p i n : Nat} {r : Rule}
    (live : s.revoked = false) (ok : permitted g s p i n r) :
    let after := (step g s (.approve p i n r)).1
    after.active = some r ∧ after.pending = none ∧ ¬ permitted g after p i n r ∧
    step g after (.approve p i n r) = (after, []) := by
  simp [step, live, ok]
  simp [permitted]

theorem revoked_stays_revoked (g : Grant) (s : State) (es : List Event)
    (revoked : s.revoked = true) : run g s es = (s, []) := by
  induction es with
  | nil => rfl
  | cons e es ih => simp [run, step, revoked, ih]

theorem revocation_stops_all_future_requests (g : Grant) (s : State) (es : List Event) :
    (run g s (.revoke g.owner g.id :: es)).2 = [] := by
  cases h : s.revoked with
  | true => rw [revoked_stays_revoked _ _ _ h]
  | false =>
    have stop := revoked_stays_revoked g
      {s with revoked := true, pending := none, active := none} es rfl
    simp [run, step, h, stop]

theorem step_balance (g : Grant) (s : State) (e : Event) :
    ((step g s e).2.map charge).sum + (step g s e).1.left = s.left := by
  cases e <;> simp only [step] <;> (repeat' split) <;> first
    | exact within_allowance _ _ _ _
    | simp

/-- Every finite history accounts for every unit across revisions and refusals. -/
theorem conservation (g : Grant) (s : State) (es : List Event) :
    ((run g s es).2.map charge).sum + (run g s es).1.left = s.left := by
  induction es generalizing s with
  | nil => simp [run]
  | cons e es ih =>
    simp only [run, List.map_append, List.sum_append, Nat.add_assoc]
    rw [ih, step_balance]

/-- Inspect the original request, its matching rule and its evidence at the
moment of admission. The approved response never chooses its own scope. -/
def Within (g : Grant) (now : Nat) (q : Request) : Prop :=
  q.caller = g.caller ∧ q.rule.target = g.target ∧ q.rule.operation = g.operation ∧
  0 < q.rule.units ∧ q.sample.writer = g.writer ∧ q.sample.target = g.target ∧
  q.sample.signal = g.signal ∧ q.sample.tick ≤ now ∧ now - q.sample.tick ≤ g.maxAge ∧
  triggered q.rule q.sample.value = true

theorem step_supported {g : Grant} {s : State} {e : Event} {q : Request}
    (h : q ∈ (step g s e).2) :
    ∃ now, e = .request now q ∧ s.revoked = false ∧ s.active = some q.rule ∧ Within g now q := by
  cases live : s.revoked with
  | true => simp [step, live] at h
  | false =>
    cases e with
    | request now original =>
      simp only [step, live, Bool.false_eq_true, ↓reduceIte] at h
      obtain ⟨member, approved, evidence⟩ := Foundation.supported h
      have eq := List.mem_singleton.mp member
      subst original
      exact ⟨now, rfl, rfl, by simpa [contract, eq_comm] using approved, evidence⟩
    | _ => simp only [step, live, Bool.false_eq_true, ↓reduceIte] at h <;>
           split at h <;> simp at h

/-- A witness for each effect, even across an arbitrary number of changes. -/
theorem history_supported {g : Grant} {s : State} {es : List Event} {q : Request}
    (h : q ∈ (run g s es).2) :
    ∃ before after now, es = before ++ .request now q :: after ∧
      (run g s before).1.revoked = false ∧
      (run g s before).1.active = some q.rule ∧ Within g now q := by
  induction es generalizing s with
  | nil => simp [run] at h
  | cons e es ih =>
    rw [run, List.mem_append] at h
    rcases h with first | later
    · obtain ⟨now, rfl, live, active, evidence⟩ := step_supported first
      exact ⟨[], es, now, rfl, live, active, evidence⟩
    · obtain ⟨pre, post, now, eq, live, active, evidence⟩ := ih later
      exact ⟨e :: pre, post, now, by rw [eq]; rfl, live, active, evidence⟩

/-- If a field started empty, some earlier event set its current value.
Return the state just before that event, including its proposal number. -/
private theorem origin {α : Type} (g : Grant) (field : State → Option α)
    (s : State) (es : List Event) (r : α)
    (start : field s ≠ some r) (finish : field (run g s es).1 = some r) :
    ∃ pre e post, es = pre ++ e :: post ∧ field (run g s pre).1 ≠ some r ∧
      field (step g (run g s pre).1 e).1 = some r := by
  induction es generalizing s with
  | nil => exact (start finish).elim
  | cons e es ih =>
    by_cases h : field (step g s e).1 = some r
    · exact ⟨[], e, es, rfl, start, h⟩
    obtain ⟨pre, event, post, eq, before, after⟩ := ih _ h finish
    exact ⟨e :: pre, event, post, by rw [eq]; rfl, before, after⟩

private def candidate (s : State) : Option (Nat × Rule) :=
  s.pending.map (s.serial, ·)

private theorem pending_requires_proposal {g : Grant} {s : State} {e : Event} {r : Rule} {n : Nat}
    (pending : candidate (step g s e).1 = some (n, r))
    (changed : candidate s ≠ some (n, r)) :
    e = .propose g.caller r ∧ n = s.serial + 1 := by
  cases e <;> simp only [step] at pending <;> (repeat' split at pending) <;>
    first | exact (changed pending).elim | contradiction | skip
  rename_i h
  simp [candidate] at pending
  rw [h, pending.2, pending.1] <;> simp

/-- No initial approvals. Find an actual proposal, then its owner's
approval of the same contents, then the request, all in that order. -/
theorem authority_boundary {g : Grant} {es : List Event} {q : Request}
    (h : q ∈ (run g (initial g) es).2) :
    ∃ a b c d n now,
      es = a ++ .propose g.caller q.rule :: (b ++ .approve g.owner g.id n q.rule ::
        (c ++ .request now q :: d)) ∧
      n = (run g (initial g) a).1.serial + 1 ∧ g.owner ≠ g.caller ∧ Within g now q := by
  obtain ⟨pre, post, now, history, _, active, scope⟩ := history_supported h
  obtain ⟨before, approve, c, approvals, old, new⟩ :=
    origin g State.active (initial g) pre q.rule (by simp [initial]) active
  obtain ⟨eq, different, pending, _⟩ := activation_requires_approval new old
  let prev := (run g (initial g) before).1
  have tagged : candidate prev = some (prev.serial, q.rule) := by
    simp [candidate, prev, pending]
  obtain ⟨a, proposal, b, proposals, was, isNow⟩ :=
    origin g candidate (initial g) before _ (by simp [candidate, initial]) tagged
  obtain ⟨pe, serial⟩ := pending_requires_proposal isNow was
  refine ⟨a, b, c, post, prev.serial, now, ?_, serial, different, scope⟩
  unfold prev
  rw [history, approvals, eq, proposals, pe]
  simp [List.append_assoc]

/-- The boundary still permits a useful change. A smaller approved
response can fit the remaining allowance where the original would wait. -/
theorem smaller_response :
    let g : Grant := ⟨1, 9, 2, 3, 4, 5, 6, 1, 3⟩
    let r : Rule := ⟨7, 3, 4, 2, true, 30⟩
    let replacement := { r with units := 1 }
    let sample : Sample := ⟨5, 3, 6, 0, 20⟩
    let trace := [Event.propose 2 r, .approve 9 1 1 r, .request 0 ⟨2, r, sample⟩,
                  .propose 2 replacement, .request 1 ⟨2, replacement, sample⟩,
                  .approve 9 1 2 replacement, .request 1 ⟨2, replacement, sample⟩]
    let result := run g (initial g) trace
    result.2.map charge = [2, 1] ∧ result.1.left = 0 := by decide +kernel

end Revision
