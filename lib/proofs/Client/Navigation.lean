-- SPDX-License-Identifier: MPL-2.0

import Ring.Disclosure

/- A field can name the same target twice, once as a member and once
   under a private label. A link keeps the original field and direction.
   A number stands for each distinct field, label or participant. -/
namespace Navigation
open Foundation (Key)
open Systems

inductive Role where
  | member
  | reference (label : Nat)
  deriving DecidableEq

structure Link where
  source : Key
  field : Nat
  role : Role
  target : Key
  deriving DecidableEq

def allowed (w : World) (c : Chain) (e : Link) : Bool :=
  disclose w c (.member e.source e.target) &&
    (e.role == .member || allows w c (.inspect e.source))

def index (w : World) (c : Chain) (edges : List Link) :=
  edges.filter (allowed w c)

inductive Direction where
  | links
  | references
  | members

def matchesKey (k : Key) : Direction → Link → Bool
  | .links, e => e.source == k
  | .references, e => e.target == k
  | .members, e => e.source == k && e.role == .member

def select (shown : List Link) (k : Key) (d : Direction) :=
  shown.filter (matchesKey k d)

-- An offset models a private iterator over disclosed rows. It is never
-- an offset into the underlying records or the global decision journal.
def page {α : Type} (rows : List α) (pos limit : Nat) : List α × Bool :=
  let rest := rows.drop pos
  (rest.take limit, decide (limit < rest.length))

theorem converse (shown : List Link) (e : Link) :
    e ∈ select shown e.source .links ↔ e ∈ select shown e.target .references := by
  simp [select, matchesKey]

theorem membersOnly {shown : List Link} {k : Key} {e : Link}
    (found : e ∈ select shown k .members) : e.role = .member ∧ e.source = k := by
  simp [select, matchesKey] at found
  exact ⟨found.2.2, found.2.1⟩

theorem confined {w : World} {c : Chain} {edges : List Link} {e : Link}
    {k : Key} {d : Direction} {pos limit : Nat}
    (found : e ∈ (page (select (index w c edges) k d) pos limit).1) :
    e ∈ edges ∧ visible w c e.source = true ∧ visible w c e.target = true ∧
    allows w c (.link e.source e.target) = true ∧
    (e.role = .member ∨ allows w c (.inspect e.source) = true) := by
  have seen := List.mem_of_mem_drop (List.mem_of_mem_take found)
  have authorized := (List.mem_filter.mp (List.mem_filter.mp seen).1)
  simpa [allowed, disclose, and_assoc] using authorized

theorem hiddenInsertion (w : World) (c : Chain) (before after : List Link) (e : Link)
    (hidden : allowed w c e = false) (k : Key) (d : Direction) (pos limit : Nat) :
    page (select (index w c (before ++ e :: after)) k d) pos limit =
    page (select (index w c (before ++ after)) k d) pos limit := by
  simp [index, List.filter_append, hidden]

theorem resume {α : Type} (rows : List α) (pos limit : Nat) :
    (page rows pos limit).1 ++ (rows.drop pos).drop limit = rows.drop pos :=
  List.take_append_drop _ _

theorem more {α : Type} (rows : List α) (pos limit : Nat) :
    (page rows pos limit).2 = true ↔ ((rows.drop pos).drop limit) ≠ [] := by
  simp [page]
  omega

-- Only membership contributes facts for routing. Even those facts
-- cannot alter which participant may operate a target.
def expand (w : World) (edges : List Link) : World :=
  w ++ edges.filterMap fun e =>
    if e.role == .member then some (.member e.source e.target) else none

theorem regroup (w : World) (edges : List Link) : Regroup w (expand w edges) := by
  intro f keep
  refine ⟨fun h => List.mem_append_left _ h, fun h => ?_⟩
  rcases List.mem_append.mp h with hit | extra
  · exact hit
  obtain ⟨e, _, eq⟩ := List.mem_filterMap.mp extra
  split at eq
  · cases eq
    contradiction
  · contradiction

theorem targetGrant (w : World) (edges : List Link) (c : Chain) (a b : Key) :
    routed (expand w edges) c a b = true ↔
      Path (view (expand w edges) c) a b ∧ allows w c (.operate b) = true :=
  exactTarget (regroup w edges) c a b

theorem referenceAddsNoRoute (w : World) (edges : List Link) (a b : Key) (f label : Nat) :
    expand w (⟨a, f, .reference label, b⟩ :: edges) = expand w edges := by
  simp [expand]

-- One row per affected address, newest first. The value is the already
-- projected reading. This model checks the selection of decisions, not
-- the host's field decoder. A cleanup step need not supply a value.
structure Decision where
  key : Key
  accepted : Bool
  supplies : Bool
  actor : Nat
  deriving DecidableEq

abbrev Permit := Nat → Key → Bool

def history (w : World) (c : Chain) (permit : Permit) (k : Key) (log : List Decision) :=
  if allows w c (.see k) && c.all (fun p => permit p k) then
    log.filter fun r => r.accepted && r.key == k
  else []

def why (w : World) (c : Chain) (permit : Permit) (k : Key) (log : List Decision) :=
  if visible w c k then (history w c permit k log).find? (·.supplies) else none

theorem exactHistory {w : World} {c : Chain} {permit : Permit} {k : Key}
    {log : List Decision} {r : Decision} (hit : r ∈ history w c permit k log) :
    r ∈ log ∧ r.accepted = true ∧ r.key = k ∧ allows w c (.see k) = true ∧
      ∀ p ∈ c, permit p k = true := by
  unfold history at hit
  split at hit
  · next ok =>
    simp [Bool.and_eq_true, List.all_eq_true] at hit ok
    exact ⟨hit.1, hit.2.1, hit.2.2, ok.1, ok.2⟩
  · contradiction

theorem privateAttempt (w : World) (c : Chain) (permit : Permit) (k : Key)
    (before after : List Decision) (r : Decision)
    (privateRow : r.accepted = false ∨ r.key ≠ k) :
    history w c permit k (before ++ r :: after) = history w c permit k (before ++ after) := by
  rcases privateRow with h | h <;> simp [history, List.filter_append, h]

theorem currentCause {w : World} {c : Chain} {permit : Permit} {k : Key}
    {log : List Decision} {r : Decision} (hit : why w c permit k log = some r) :
    visible w c k = true ∧ r ∈ history w c permit k log ∧ r.supplies = true := by
  unfold why at hit
  split at hit
  · next ok => exact ⟨ok, List.mem_of_find?_eq_some hit, List.find?_some hit⟩
  · contradiction

-- Pick any eligible write. It must be the answer if *all* newer rows
-- are refusals, other addresses or changes that supplied no value.
theorem latest (w : World) (c : Chain) (permit : Permit) (k : Key)
    (before after : List Decision) (r : Decision)
    (live : visible w c k = true) (see : allows w c (.see k) = true)
    (read : c.all (fun p => permit p k) = true)
    (accept : r.accepted = true) (exactKey : r.key = k) (value : r.supplies = true)
    (skip : ∀ d ∈ before, d.accepted = false ∨ d.key ≠ k ∨ d.supplies = false) :
    why w c permit k (before ++ r :: after) = some r := by
  induction before with
  | nil => simp [why, history, live, see, read, accept, exactKey, value]
  | cons d ds ih =>
    have tail := ih (fun x h => skip x (List.mem_cons_of_mem _ h))
    by_cases installed : (d.accepted && d.key == k) = true
    · have h := Bool.and_eq_true_iff.mp installed
      have ignored := skip d (by simp)
      have empty : d.supplies = false := by
        simpa [h.1, beq_iff_eq.mp h.2] using ignored
      simpa [why, history, live, see, read, h.1, beq_iff_eq.mp h.2, empty] using tail
    · have noHit : d.accepted = false ∨ d.key ≠ k := by
        cases h : d.accepted with
        | false => exact Or.inl rfl
        | true => exact Or.inr (by simpa [h] using installed)
      rcases noHit with h | h <;> simpa [why, history, live, see, read, h] using tail

end Navigation
