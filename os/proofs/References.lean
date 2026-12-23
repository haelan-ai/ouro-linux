-- SPDX-License-Identifier: MPL-2.0

/- A type address selects a declaration. Only that declaration, the read
   grant and the exact target can supply a value. In this model a wire
   name is an opaque token. A rename may change every token at once. -/
namespace References

inductive Class where
  | state | excluded | secret | intent
  deriving DecidableEq

structure Subject where
  space : Nat
  kind : Nat
  deriving DecidableEq

structure Contract where
  subject : Subject
  role : Class
  prerequisite : Bool

structure Target where
  wire : Nat
  id : Nat
  field : Nat
  deriving DecidableEq

inductive Reach where
  | all | space (ns : Nat) | kind (k : Subject) | none

def matchesSubject (r : Reach) (s : Subject) : Bool :=
  match r with
  | .all => true
  | .space n => decide (n = s.space)
  | .kind k => decide (k = s)
  | .none => false

-- A build dependency names a producer. It grants no authority.
def wants (read : Bool) (reach : Reach) (c : Contract) : Bool :=
  read && matchesSubject reach c.subject

def available (c : Option Contract) (r : Reach) : Bool :=
  match c with
  | some d => decide (d.role = .state) && matchesSubject r d.subject
  | none => false

def blocks (c : Option Contract) (needed holds : Bool) : Bool :=
  match c with
  | some d => decide (d.role = .state) && d.prerequisite && needed && !holds
  | none => false

structure Sample where
  key : Target
  value : Nat
  masked : Bool

def copy (allowed : Bool) (t : Target) (v : Sample) : Option Nat :=
  if allowed && decide (t = v.key) && !v.masked then some v.value else none

abbrev Catalog := Nat → Option Contract

def resolve (db : Catalog) (r : Reach) (t : Target) (v : Sample) : Option Nat :=
  copy (available (db t.wire) r) t v

def move (f : Nat → Nat) (t : Target) := { t with wire := f t.wire }

theorem exactSource (db : Catalog) (r : Reach) (t : Target) (v : Sample) (x : Nat)
    (h : resolve db r t v = some x) :
    ∃ c, db t.wire = some c ∧ c.role = .state ∧ matchesSubject r c.subject = true ∧
         t = v.key ∧ v.masked = false ∧ v.value = x := by
  cases hc : db t.wire with
  | none => simp [resolve, hc, available, copy] at h
  | some c =>
    refine ⟨c, rfl, ?_⟩
    simp [resolve, hc, available, copy] at h
    simpa only [and_assoc] using h

theorem hidden (c : Option Contract) :
    available c .none = available none .all := by
  cases c <;> simp [available, matchesSubject]

theorem masked (db : Catalog) (r : Reach) (t : Target) (v : Sample)
    (h : v.masked = true) : resolve db r t v = none := by
  simp [resolve, copy, h]

theorem gate (c : Contract) (needed holds : Bool) :
    blocks (some c) needed holds = true ↔
    c.role = .state ∧ c.prerequisite = true ∧ needed = true ∧ holds = false := by
  simp [blocks, and_assoc]

theorem kindIsExact (c : Contract) (k : Subject) :
    wants true (.kind k) c = true ↔ k = c.subject := by
  simp [wants, matchesSubject]

theorem sameTarget (f : Nat → Nat) (inj : ∀ a b, f a = f b → a = b) (x y : Target) :
    move f x = move f y ↔ x = y := by
  have eq : ∀ a b, f a = f b ↔ a = b := fun a b => ⟨inj a b, congrArg f⟩
  cases x; cases y
  simp [move, eq]

-- The correspondence is required for every old name. Newly introduced
-- names outside the image have no effect on existing references.
theorem transport (old fresh : Catalog) (f : Nat → Nat)
    (inj : ∀ a b, f a = f b → a = b) (same : ∀ n, fresh (f n) = old n)
    (r : Reach) (t : Target) (v : Sample) (needed holds read : Bool) :
    resolve fresh r (move f t) { v with key := move f v.key } = resolve old r t v ∧
    available (fresh (f t.wire)) r = available (old t.wire) r ∧
    blocks (fresh (f t.wire)) needed holds = blocks (old t.wire) needed holds ∧
    (fresh (f t.wire)).map (wants read r) = (old t.wire).map (wants read r) := by
  have coord : (move f t).wire = f t.wire := rfl
  simp [resolve, copy, coord, same, sameTarget f inj]

-- Why require an injective mapping? A collision can substitute a value.
theorem collision :
    ∃ t v, copy true t v = none ∧
    copy true (move (fun _ => 0) t) { v with key := move (fun _ => 0) v.key } = some 7 := by
  exact ⟨⟨1, 3, 4⟩, ⟨⟨2, 3, 4⟩, 7, false⟩, by decide⟩

#print axioms exactSource
#print axioms hidden
#print axioms masked
#print axioms gate
#print axioms kindIsExact
#print axioms sameTarget
#print axioms transport
#print axioms collision
end References
