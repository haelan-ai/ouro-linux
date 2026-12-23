-- SPDX-License-Identifier: MPL-2.0

import Ring.Disclosure

/- A write is evaluated against one snapshot. The host authenticates c.
   valid summarizes the schema and reference checks. locked is the
   immutable set of release descriptions and admitted schemas.
   The projection models a single desired field at each address. -/
namespace Transitions
open Foundation (Key)
open Systems

structure Request where
  actors : Chain
  target : Key
  via : Option Key
  value : Bool
  valid : Bool

structure State where
  world : World
  locked : Key → Bool
  data : Key → Bool
  trace : List (Request × Bool)

def authorize (s : State) (r : Request) : Bool :=
  match r.via with
  | none => allows s.world r.actors (.operate r.target)
  | some root => routed s.world r.actors root r.target

def admit (s : State) (r : Request) :=
  authorize s r && !s.locked r.target && r.valid

def apply (s : State) (r : Request) : State :=
  let ok := admit s r
  { s with
    data := if ok then fun k => if k = r.target then r.value else s.data k else s.data
    trace := (r, ok) :: s.trace }

theorem exact (s : State) (r : Request) (yes : admit s r = true) :
    r.actors ≠ [] ∧ ∀ p ∈ r.actors, Fact.grant p (.operate r.target) ∈ s.world := by
  have authorized := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp yes).1).1
  apply (eachGrant ..).mp
  unfold authorize at authorized
  split at authorized
  · exact authorized
  · exact (Bool.and_eq_true_iff.mp authorized).2

theorem traced (s : State) (r : Request) :
    (apply s r).trace = (r, admit s r) :: s.trace := rfl

theorem refused (s : State) (r : Request) (no : admit s r = false) :
    (apply s r).data = s.data ∧ (apply s r).world = s.world := by
  simp [apply, no]

theorem admitted (s : State) (r : Request) (yes : admit s r = true) :
    (apply s r).data r.target = r.value ∧ r.valid = true := by
  exact ⟨by simp [apply, yes], (Bool.and_eq_true_iff.mp yes).2⟩

theorem protectedRecord (s : State) (r : Request) (k : Key) (locked : s.locked k = true) :
    (apply s r).data k = s.data k := by
  by_cases same : k = r.target
  · subst k
    simp [apply, admit, locked]
  · simp [apply]
    split <;> simp [same]

/-- No sequence of scalar writes edits authority or release protections. -/
theorem forever (s : State) (rs : List Request) :
    (rs.foldl apply s).world = s.world ∧
    (rs.foldl apply s).locked = s.locked ∧
    ∀ k, s.locked k = true → (rs.foldl apply s).data k = s.data k := by
  induction rs generalizing s with
  | nil => simp
  | cons r rs ih =>
    obtain ⟨w, l, d⟩ := ih (apply s r)
    exact ⟨w, l, fun k hk => (d k hk).trans (protectedRecord s r k hk)⟩

/-- The host has admitted a withdrawal. Even a remembered route cannot
    make a subsequent request pass using the previous decision. -/
def withdraw (s : State) (p : Nat) (k : Key) : State :=
  { s with world := s.world.filter (· != Fact.grant p (.operate k)) }

theorem afterWithdrawal (s : State) (r : Request) (p : Nat) (acting : p ∈ r.actors) :
    admit (withdraw s p r.target) r = false := by
  cases h : admit (withdraw s p r.target) r with
  | false => rfl
  | true =>
    have impossible := (exact _ _ h).2 p acting
    simp [withdraw] at impossible

end Transitions
