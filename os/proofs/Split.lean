-- SPDX-License-Identifier: MPL-2.0

import Requests

/- One declared request and its mixed output. Positions in the original
   sequence distinguish two admissions even if their keys are identical. -/
namespace Split

inductive Source where
  | request | mixed
  deriving DecidableEq

inductive Target where
  | action | state | result
  deriving DecidableEq

def original : Target → Source
  | .action => .request
  | .state | .result => .mixed

inductive Cause where
  | admission | observation | answer (position : Nat)
  deriving DecidableEq

def destination : Cause → Target
  | .admission => .action
  | .observation => .state
  | .answer _ => .result

def parent : Cause → Option Nat
  | .answer n => some n
  | _ => none

inductive Change where
  | create | update | delete
  deriving DecidableEq

-- The body stands for all unchanged evidence, including the exact bytes,
-- writer, version, and any history object linked to this event.
structure Entry (α : Type) where
  id : Nat
  op : Change
  cause : Cause
  body : α

structure View (α : Type) where
  id : Nat
  op : Change
  target : Target
  link : Option Nat
  body : α

variable {α : Type}

def showEntry (e : Entry α) : View α :=
  ⟨e.id, e.op, destination e.cause, parent e.cause, e.body⟩

def recover (v : View α) : Option (Entry α) := do
  let cause ← match v.target, v.link with
    | .action, none => some Cause.admission
    | .state, none => some Cause.observation
    | .result, some n => some (Cause.answer n)
    | _, _ => none
  return ⟨v.id, v.op, cause, v.body⟩

theorem roundTrip (xs : List (Entry α)) :
    (xs.map showEntry).mapM recover = some xs := by
  induction xs with
  | nil => rfl
  | cons e xs ih =>
    cases e with
    | mk id op cause body =>
      cases cause <;> simp [List.mapM_cons, showEntry, recover, destination, parent, ih]

-- A right is evaluated against the original collection and ID. It may
-- depend on the principal, operation and surrounding state in any way.
def source : Cause → Source
  | .admission => .request
  | _ => .mixed

theorem sameAuthority {β : Type} (decideAt : Source → Nat → β) (e : Entry α) :
    decideAt (original (showEntry e).target) (showEntry e).id =
      decideAt (source e.cause) e.id := by
  cases e with
  | mk id op cause body => cases cause <;> rfl

-- An edge points to the precise earlier creation, never to the most recent
-- request with a matching string. Prove both directions, including absence.
def edge (xs : List (Entry α)) (i j : Nat) : Prop :=
  i < j ∧ ∃ a r, xs[i]? = some a ∧ xs[j]? = some r ∧
    a.op = .create ∧ a.cause = .admission ∧ r.cause = .answer i ∧ a.id = r.id

def link (vs : List (View α)) (i j : Nat) : Prop :=
  i < j ∧ ∃ a r, vs[i]? = some a ∧ vs[j]? = some r ∧
    a.op = .create ∧ a.target = .action ∧ r.target = .result ∧ r.link = some i ∧ a.id = r.id

theorem sameEdges (xs : List (Entry α)) (i j : Nat) :
    link (xs.map showEntry) i j ↔ edge xs i j := by
  unfold link edge
  rw [List.getElem?_map, List.getElem?_map]
  cases xs[i]? with
  | none => simp
  | some a =>
    cases xs[j]? with
    | none => simp
    | some r =>
      cases a with | mk _ _ ac _ =>
        cases r with | mk _ _ rc _ =>
          cases ac <;> cases rc <;> simp [showEntry, destination, parent]

-- One shared slot per ID. Expiration removes the request first and
-- then its owned answer. Until that deletion, the slot is unavailable.
inductive Slot where
  | free | observed | reserved (atIndex : Nat) (present : Bool) | retiring (atIndex : Nat)
  deriving DecidableEq

def owner : Slot → Option Nat
  | .reserved i _ | .retiring i => some i
  | _ => none

def advance (s : Slot) (n : Nat) (op : Change) (why : Cause) : Option Slot :=
  match why, op, s with
  | .observation, .create, .free => some .observed
  | .observation, .update, .observed => some .observed
  | .observation, .delete, .observed => some .free
  | .admission, .create, .free => some (.reserved n false)
  | .admission, .update, .reserved i b => some (.reserved i b)
  | .admission, .delete, .reserved i b => some (if b then .retiring i else .free)
  | .answer k, .create, .reserved i false
  | .answer k, .update, .reserved i true => if k = i then some (.reserved i true) else none
  | .answer k, .delete, .reserved i true => if k = i then some (.reserved i false) else none
  | .answer k, .delete, .retiring i => if k = i then some .free else none
  | _, _, _ => none

theorem sharedSlot (s : Slot) (n : Nat) :
    (advance s n .create .admission).isSome = true ↔ s = .free := by
  cases s <;> simp [advance]

theorem pinned (s t : Slot) (n i : Nat) (op : Change)
    (ok : advance s n op (.answer i) = some t) : owner s = some i := by
  cases s <;> cases op <;> simp [advance, owner] at *
  all_goals try split at ok
  all_goals simp_all

-- A previous reservation can survive or disappear. Only a new admission
-- at the current position can establish a new one.
theorem origin (s t : Slot) (n i : Nat) (op : Change) (why : Cause)
    (ok : advance s n op why = some t) (h : owner t = some i) :
    owner s = some i ∨ (why = .admission ∧ op = .create ∧ i = n) := by
  cases s <;> cases op <;> cases why <;> simp [advance] at ok
  all_goals repeat split at ok
  all_goals grind [owner]

-- A complete admitted prefix for all IDs, in the original order.
inductive Valid : List (Entry α) → (Nat → Slot) → Prop where
  | start : Valid [] (fun _ => .free)
  | add {xs : List (Entry α)} {slots : Nat → Slot} {t : Slot} (e : Entry α)
      (prior : Valid xs slots)
      (ok : advance (slots e.id) xs.length e.op e.cause = some t) :
      Valid (xs ++ [e]) (fun id => if id = e.id then t else slots id)

theorem earlier {xs : List (Entry α)} {slots : Nat → Slot}
    (valid : Valid xs slots) (id i : Nat) (h : owner (slots id) = some i) :
    ∃ a, xs[i]? = some a ∧ a.op = .create ∧ a.cause = .admission ∧ a.id = id := by
  induction valid with
  | start => simp [owner] at h
  | @add xs slots t e _ ok ih =>
    have prior (old : owner (slots id) = some i) :
        ∃ a, (xs ++ [e])[i]? = some a ∧ a.op = .create ∧ a.cause = .admission ∧ a.id = id := by
      obtain ⟨a, pos, evidence⟩ := ih old
      exact ⟨a, by rw [List.getElem?_append_left (by exact (List.getElem?_eq_some_iff.mp pos).choose), pos], evidence⟩
    by_cases same : id = e.id
    · subst id
      simp at h
      rcases origin _ _ _ _ _ _ ok h with old | ⟨why, op, eq⟩
      · exact prior old
      · exact ⟨e, by simp [eq], op, why, rfl⟩
    · exact prior (by simpa [same] using h)

theorem genuine {xs : List (Entry α)} {slots : Nat → Slot} (e : Entry α)
    (valid : Valid xs slots) (i : Nat) (reply : e.cause = .answer i) (t : Slot)
    (ok : advance (slots e.id) xs.length e.op e.cause = some t) :
    link ((xs ++ [e]).map showEntry) i xs.length := by
  rw [sameEdges]
  rw [reply] at ok
  obtain ⟨a, pos, op, why, same⟩ := earlier valid _ _ (pinned _ _ _ _ _ ok)
  have lt : i < xs.length := (List.getElem?_eq_some_iff.mp pos).choose
  exact ⟨lt, a, e, by rw [List.getElem?_append_left lt, pos], by simp, op, why, reply, same⟩

-- Each result in a whole, valid history has an earlier, genuine cause.
theorem allReplies {xs : List (Entry α)} {slots : Nat → Slot}
    (valid : Valid xs slots) (j : Nat) (e : Entry α) (i : Nat)
    (atJ : xs[j]? = some e) (reply : e.cause = .answer i) :
    link (xs.map showEntry) i j := by
  induction valid with
  | start => simp at atJ
  | @add xs slots t last prior ok ih =>
    by_cases before : j < xs.length
    · rw [List.getElem?_append_left before] at atJ
      have old := (sameEdges xs i j).mp (ih atJ)
      obtain ⟨lt, a, r, x, y, rest⟩ := old
      rw [sameEdges]
      exact ⟨lt, a, r, by rw [List.getElem?_append_left (Nat.lt_trans lt before), x],
        by rw [List.getElem?_append_left before, y], rest⟩
    · have bound := (List.getElem?_eq_some_iff.mp atJ).choose
      simp only [List.length_append, List.length_cons, List.length_nil] at bound
      have eq : j = xs.length := by omega
      subst j
      have lastEq : last = e := by simpa using atJ
      subst last
      exact genuine _ prior _ reply _ ok

-- Any accepted observation is outside every occupied reservation.
theorem independent (slots : Nat → Slot) (k id n i : Nat) (op : Change)
    (pinnedId : owner (slots id) = some i)
    (ok : (advance (slots k) n op .observation).isSome = true) : k ≠ id := by
  intro equal
  subst k
  cases h : slots id <;> cases op <;> simp [h, owner, advance] at pinnedId ok

-- The old result collection was shared. Relabel only replies. For the
-- duration of this admission every independent observation has another ID.
structure Output where
  id : Nat
  writer : Nat
  running : Bool
  answer : Bool

def event (r : Requests.Request) (dest : Nat) (e : Output) : Requests.Event :=
  ⟨if e.answer then dest else r.result, e.id, e.writer, e.running⟩

theorem sameStages (r : Requests.Request) (dest : Nat) (es : List Output)
    (safe : ∀ e ∈ es, e.answer = false → e.id ≠ r.id) (s : Requests.Stage) :
    Requests.follow (r.rename (fun _ => dest)) s (es.map (event r dest)) =
    Requests.follow r s (es.map (event r r.result)) := by
  induction es generalizing s with
  | nil => rfl
  | cons e es ih =>
    have first : Requests.step (r.rename (fun _ => dest)) s (event r dest e) =
        Requests.step r s (event r r.result e) := by
      cases h : e.answer
      · have other := safe e (by simp) h
        simp [Requests.step, Requests.Request.rename, event, h, other]
      · simp [Requests.step, Requests.Request.rename, event, h]
    simp only [Requests.follow, List.map_cons, List.foldl_cons, first]
    exact ih (fun e mem => safe e (by simp [mem])) _

theorem sameDelegation (r : Requests.Request) (dest : Nat) (es : List Output)
    (safe : ∀ e ∈ es, e.answer = false → e.id ≠ r.id)
    (time writer : Nat) (allowed : Bool) :
    Requests.authority (r.rename (fun _ => dest))
        (Requests.follow (r.rename (fun _ => dest)) .waiting (es.map (event r dest))) time writer allowed =
    Requests.authority r (Requests.follow r .waiting (es.map (event r r.result))) time writer allowed := by
  rw [sameStages r dest es safe]
  rfl

theorem separateSlotsChangeAdmission :
    let s := Slot.observed
    (advance s 0 .create .admission).isSome ≠ (advance .free 0 .create .admission).isSome := by
  decide +kernel

#print axioms roundTrip
#print axioms sameAuthority
#print axioms sameEdges
#print axioms sharedSlot
#print axioms pinned
#print axioms origin
#print axioms earlier
#print axioms genuine
#print axioms allReplies
#print axioms independent
#print axioms sameStages
#print axioms sameDelegation
#print axioms separateSlotsChangeAdmission
end Split
