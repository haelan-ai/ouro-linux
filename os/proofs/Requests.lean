-- SPDX-License-Identifier: MPL-2.0

/- A request is one admission, pinned to a writer connection and result
   key. A name is a coordinate in one presentation of the catalog. The
   caller and its grant come only from the admitted request. -/
namespace Requests

structure Request where
  result : Nat
  id : Nat
  writer : Nat
  caller : Nat
  grant : List Nat
  deadline : Nat

inductive Stage where
  | waiting | running | closed
  deriving DecidableEq, Repr

structure Event where
  result : Nat
  id : Nat
  writer : Nat
  running : Bool

/-- A result for another operation or ID is unrelated. A foreign writer
    cannot supply an event for a reserved key. Deletion, disconnection
    and any non-running phase close this admission. -/
def step (r : Request) (s : Stage) (e : Event) : Stage :=
  if s = .closed then .closed
  else if e.result = r.result ∧ e.id = r.id ∧ e.writer = r.writer then
    if e.running then .running else .closed
  else s

def follow (r : Request) (s : Stage) (events : List Event) :=
  events.foldl (step r) s

/-- At the instant of admission, a delegate also needs the program's own
    grant and an active registration. The deadline is exclusive. -/
def authority (r : Request) (s : Stage) (time writer : Nat) (allowed : Bool) :=
  if allowed ∧ writer = r.writer ∧ time < r.deadline ∧ s = .running then
    some (r.caller, r.grant)
  else none

def Request.rename (r : Request) (f : Nat → Nat) := { r with result := f r.result }
def Event.rename (e : Event) (f : Nat → Nat) := { e with result := f e.result }

theorem same_step (r : Request) (s : Stage) (e : Event) (f : Nat → Nat)
    (distinct : ∀ a b, f a = f b ↔ a = b) :
    step (r.rename f) s (e.rename f) = step r s e := by
  by_cases h : e.result = r.result
  · simp [step, Request.rename, Event.rename, h]
  · have ne := mt (distinct e.result r.result).mp h
    simp [step, Request.rename, Event.rename, h, ne]

theorem same_history (r : Request) (events : List Event) (s : Stage)
    (f : Nat → Nat) (distinct : ∀ a b, f a = f b ↔ a = b) :
    follow (r.rename f) s (events.map (fun e => e.rename f)) = follow r s events := by
  induction events generalizing s with
  | nil => rfl
  | cons e rest ih =>
    simp only [follow, List.map_cons, List.foldl_cons, same_step r s e f distinct]
    exact ih _

/-- Exact equality includes refusals, caller identity and every permission. -/
theorem same_authority (r : Request) (events : List Event) (t w : Nat) (a : Bool)
    (f : Nat → Nat) (distinct : ∀ i j, f i = f j ↔ i = j) :
    authority (r.rename f) (follow (r.rename f) .waiting (events.map (fun e => e.rename f))) t w a =
    authority r (follow r .waiting events) t w a := by
  rw [same_history r events .waiting f distinct]
  rfl

theorem only_given (r : Request) (s : Stage) (t w : Nat) (a : Bool)
    (c : Nat) (g : List Nat) (h : authority r s t w a = some (c, g)) :
    a = true ∧ w = r.writer ∧ t < r.deadline ∧ s = .running ∧ c = r.caller ∧ g = r.grant := by
  unfold authority at h
  split at h
  · rename_i ok
    cases h
    exact ⟨ok.1, ok.2.1, ok.2.2.1, ok.2.2.2, rfl, rfl⟩
  · contradiction

theorem unrelated (r : Request) (s : Stage) (e : Event)
    (other : e.result ≠ r.result ∨ e.id ≠ r.id ∨ e.writer ≠ r.writer) :
    step r s e = s := by
  unfold step
  split
  · simp_all
  · split
    · rcases other with h | h | h <;> simp_all
    · rfl

theorem stays_closed (r : Request) (events : List Event) :
    follow r .closed events = .closed := by
  induction events with
  | nil => rfl
  | cons e rest ih => simpa [follow, step] using ih

theorem no_revival (r : Request) (s : Stage) (rest : List Event)
    (t w : Nat) (a : Bool) :
    authority r (follow r (step r s ⟨r.result, r.id, r.writer, false⟩) rest) t w a = none := by
  have closes : step r s ⟨r.result, r.id, r.writer, false⟩ = .closed := by
    cases s <;> simp [step]
  rw [closes, stays_closed]
  simp [authority]

theorem no_extension (r : Request) (s : Stage) (t later w : Nat) (a : Bool)
    (over : r.deadline ≤ t) (forward : t ≤ later) : authority r s later w a = none := by
  simp [authority, Nat.not_lt.mpr (Nat.le_trans over forward)]

theorem works (r : Request) (t : Nat) (in_time : t < r.deadline) :
    authority r (step r .waiting ⟨r.result, r.id, r.writer, true⟩) t r.writer true =
      some (r.caller, r.grant) := by
  simp [step, authority, in_time]

/-- Why preserving distinct identities matters. -/
theorem collision_changes_decision :
    let r : Request := ⟨1, 7, 2, 9, [3], 5⟩
    let e : Event := ⟨2, 7, 2, true⟩
    let f := fun _ : Nat => 0
    authority r (step r .waiting e) 1 2 true ≠
      authority (r.rename f) (step (r.rename f) .waiting (e.rename f)) 1 2 true := by
  decide +kernel

/- A lookup must match the request key as well as the event stream.
   Keep the catalog identity separate from the immutable admission. -/
def lookup (name : Nat) (r : Request) (events : List Event)
    (query id t w : Nat) (a : Bool) :=
  if query = name ∧ id = r.id then authority r (follow r .waiting events) t w a
  else none

theorem same_lookup (name : Nat) (r : Request) (events : List Event)
    (query id t w : Nat) (a : Bool)
    (f : Nat → Nat) (distinct : ∀ i j, f i = f j ↔ i = j) :
    lookup (f name) (r.rename f) (events.map (fun e => e.rename f)) (f query) id t w a =
    lookup name r events query id t w a := by
  unfold lookup
  rw [same_authority r events t w a f distinct]
  simp [Request.rename, distinct]

/-- A request for another key cannot borrow this caller's authority. -/
theorem no_transfer (name : Nat) (r : Request) (events : List Event)
    (query id t w : Nat) (a : Bool) (other : query ≠ name ∨ id ≠ r.id) :
    lookup name r events query id t w a = none := by
  rcases other with h | h <;> simp [lookup, h]

/-- Reverse lookup is unique when the catalog binds a result type to
    one request type and instances preserve their IDs. -/
theorem unique_origin (resultOf : Nat → Nat)
    (distinct : ∀ i j, resultOf i = resultOf j → i = j)
    (x y i j : Nat) (same : (resultOf x, i) = (resultOf y, j)) :
    (x, i) = (y, j) := by
  obtain ⟨h, k⟩ := Prod.mk.inj same
  rw [distinct x y h, k]

end Requests

#print axioms Requests.same_lookup
#print axioms Requests.no_transfer
#print axioms Requests.unique_origin
#print axioms Requests.same_step
#print axioms Requests.same_history
#print axioms Requests.same_authority
#print axioms Requests.only_given
#print axioms Requests.unrelated
#print axioms Requests.stays_closed
#print axioms Requests.no_revival
#print axioms Requests.no_extension
#print axioms Requests.works
#print axioms Requests.collision_changes_decision
