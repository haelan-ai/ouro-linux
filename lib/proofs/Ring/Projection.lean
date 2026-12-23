-- SPDX-License-Identifier: MPL-2.0

/- One address with a note, a reference and a revision. The reference
   belongs to a different, ordinary field. The host supplies the effective
   grants after it has checked all principals and classified both ends. -/
namespace Projection

structure Access where
  see : Bool
  inspect : Bool
  track : Bool
  reveal : Bool
  edge : Bool
  target : Bool

structure Report where
  note : Nat
  sensitive : Bool
  revision : Nat

structure View where
  note : Option Nat
  linked : Bool
  revision : Option Nat
  deriving DecidableEq

def project (g : Access) (r : Report) : Option View :=
  if g.see then some {
    note := if g.inspect && (!r.sensitive || g.reveal) then some r.note else none
    linked := g.inspect && g.edge && g.target
    revision := if g.track then some r.revision else none }
  else none

theorem invisible (g : Access) (r : Report) (h : g.see = false) :
    project g r = none := by simp [project, h]

theorem privateNote (g : Access) (r : Report)
    (h : r.sensitive = true) (denied : g.reveal = false) :
    (project g r).bind View.note = none := by
  simp [project, h, denied]

theorem bothEnds (g : Access) (r : Report)
    (seen : (project g r).map View.linked = some true) :
    g.see ∧ g.inspect ∧ g.edge ∧ g.target := by
  by_cases h : g.see = true
  · simpa [project, h, and_assoc] using seen
  · simp [project, h] at seen

-- The value may change without producing a notice if its revision is
-- also withheld. A tracking grant expressly permits that distinction.
theorem hiddenChanges (g : Access) (a b i j : Nat)
    (denied : g.reveal = false) (untracked : g.track = false ∨ i = j) :
    project g ⟨a, true, i⟩ = project g ⟨b, true, j⟩ := by
  rcases untracked with h | h <;> simp [project, denied, h]

inductive Difference (α : Type) where
  | appeared (view : α)
  | changed (view : α)
  | lost

variable {α : Type} [DecidableEq α]

def difference : Option α → Option α → Option (Difference α)
  | none, none => none
  | none, some b => some (.appeared b)
  | some _, none => some .lost
  | some a, some b => if a = b then none else some (.changed b)

def receive (old : Option α) : Option (Difference α) → Option α
  | none => old
  | some .lost => none
  | some (.appeared v) | some (.changed v) => some v

theorem silent (a b : Option α) : difference a b = none ↔ a = b := by
  cases a <;> cases b <;> simp [difference]

theorem reconstruct (a b : Option α) : receive a (difference a b) = b := by
  cases a <;> cases b <;> try rfl
  rename_i x y
  by_cases h : x = y <;> simp [difference, h, receive]

theorem revoked (v : View) (g : Access) (r : Report) (h : g.see = false) :
    difference (some v) (project g r) = some .lost := by
  rw [invisible g r h]
  rfl

-- Only notices consume queue capacity. Inserting any number of reports
-- with the same projection leaves the entire remaining stream unchanged.
def stream (old : Option α) : List (Option α) → List (Difference α)
  | [] => []
  | next :: rest => (difference old next).toList ++ stream next rest

theorem quietPrefix (a : Option α) (xs rest : List (Option α))
    (same : ∀ x ∈ xs, x = a) :
    stream a (xs ++ rest) = stream a rest := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    have e := same x (by simp)
    have tail := ih (fun y hy => same y (by simp [hy]))
    simp [e, stream, (silent a a).mpr rfl, tail]

-- A request carries the revisions that justified it. A missing source
-- has no current revision. The host separately checks liveness, including
-- the deadline of a request that is still running.
structure Pin where
  key : Nat
  revision : Nat

def valid (lookup : Nat → Option Nat) (live : Nat → Bool) (pins : List Pin) : Prop :=
  ∀ p ∈ pins, lookup p.key = some p.revision ∧ live p.key

def observe (lookup : Nat → Option Nat) (live : Nat → Bool)
    (pins : List Pin) (g : Access) (r : Report) : Option View :=
  if pins.all (fun p => lookup p.key == some p.revision && live p.key)
  then project g r else none

theorem pinned (lookup : Nat → Option Nat) (live : Nat → Bool)
    (pins : List Pin) (g : Access) (r : Report) (v : View)
    (h : observe lookup live pins g r = some v) :
    valid lookup live pins ∧ project g r = some v := by
  unfold observe at h
  split at h
  · rename_i checked
    exact ⟨by simpa [valid, List.all_eq_true] using checked, h⟩
  · contradiction

theorem changedVoucher (lookup : Nat → Option Nat) (live : Nat → Bool)
    (pins : List Pin) (g : Access) (r : Report) (p : Pin) (member : p ∈ pins)
    (invalid : lookup p.key ≠ some p.revision ∨ live p.key = false) :
    observe lookup live pins g r = none := by
  cases h : observe lookup live pins g r with
  | none => rfl
  | some v =>
    obtain ⟨revision, active⟩ := (pinned lookup live pins g r v h).1 p member
    rcases invalid with changed | ended
    · exact False.elim (changed revision)
    · simp [ended] at active

end Projection
