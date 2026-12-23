-- SPDX-License-Identifier: MPL-2.0

import Foundation.Systems

/- One exclusive collection within one authenticated engine. All acquisitions
   and withdrawals arrive in order. Generation numbers are local to this
   collection. The model uses natural numbers. Rust refuses overflow. -/
namespace Ownership
open Systems

structure Handle where
  actor : Nat
  generation : Nat
  deriving DecidableEq

structure State where
  eligible : Nat → Bool
  owner : Option Nat := none
  generation : Nat := 0
  reported : Option Nat := none

def current (s : State) (h : Handle) : Bool :=
  s.owner == some h.actor && s.generation == h.generation && s.eligible h.actor

def acquire (s : State) (p : Nat) : State × Option Handle :=
  if s.eligible p && s.owner.isNone then
    ({ s with owner := some p, generation := s.generation + 1 }, some ⟨p, s.generation + 1⟩)
  else (s, none)

def giveUp (s : State) (h : Handle) : State :=
  if current s h then { s with owner := none } else s

def setGrant (s : State) (p : Nat) (allowed : Bool) : State :=
  { s with eligible := fun x => if x = p then allowed else s.eligible x
           owner := if !allowed && s.owner == some p then none else s.owner }

def live (s : State) : Bool :=
  s.owner.isSome && s.reported == some s.generation

/-- The caller supplies a credential chain ending in the actual writer.
    Even the writer must hold the independent address grant. -/
def permits (s : State) (h : Handle) (w : World) (callers : Chain)
    (target : Foundation.Key) : Bool :=
  current s h && allows w (callers ++ [h.actor]) (.operate target)

def report (s : State) (h : Handle) (w : World) (callers : Chain)
    (target : Foundation.Key) : State :=
  if permits s h w callers target then { s with reported := some s.generation } else s

theorem oneWriter {s : State} {a b : Handle}
    (first : current s a = true) (second : current s b = true) : a = b := by
  cases a
  cases b
  simp [current] at first second
  simp_all

theorem issued {s : State} {p : Nat} {next : State} {h : Handle}
    (accepted : acquire s p = (next, some h)) :
    s.eligible p = true ∧ s.owner = none ∧ h.actor = p ∧
    h.generation = s.generation + 1 ∧ current next h = true ∧ next.eligible = s.eligible := by
  unfold acquire at accepted
  split at accepted
  · rename_i ok
    simp at ok
    cases accepted
    simp [current, ok]
  · simp at accepted

theorem busy {s : State} {p : Nat} (occupied : s.owner = some p) (other : Nat) :
    acquire s other = (s, none) := by simp [acquire, occupied]

theorem exact {s : State} {h : Handle} {w : World} {chain : Chain} {k : Foundation.Key}
    (ok : permits s h w chain k = true) :
    current s h = true ∧ ∀ p ∈ chain ++ [h.actor], Fact.grant p (.operate k) ∈ w := by
  rw [permits, Bool.and_eq_true] at ok
  exact ⟨ok.1, (eachGrant.mp ok.2).2⟩

theorem withdrawal (s : State) (h : Handle) :
    current (setGrant s h.actor false) h = false := by simp [current, setGrant]

theorem refused {s : State} {h : Handle} {w : World} {chain : Chain} {k : Foundation.Key}
    (no : permits s h w chain k = false) : report s h w chain k = s := by
  simp [report, no]

theorem silence {s : State} {h : Handle} (ok : current s h = true) :
    live (giveUp s h) = false ∧ live (setGrant s h.actor false) = false := by
  have owner := ((Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp ok).1).1)
  simp [live, giveUp, ok, setGrant, eq_of_beq owner]

/-- All possible changes to ownership, including changes to eligibility. -/
inductive Action where
  | claim (p : Nat)
  | relinquish (h : Handle)
  | grant (p : Nat) (allowed : Bool)
  | write (h : Handle) (w : World) (chain : Chain) (k : Foundation.Key)

def step (s : State) : Action → State
  | .claim p => (acquire s p).1
  | .relinquish h => giveUp s h
  | .grant p allowed => setGrant s p allowed
  | .write h w chain k => report s h w chain k

/-- Once a generation has ended, no sequence of grants, reacquisitions
    or writes can revive a handle from that generation. -/
def ended (s : State) (g : Nat) : Prop :=
  g < s.generation ∨ (g = s.generation ∧ s.owner = none)

theorem persists {s : State} {g : Nat} (old : ended s g) (action : Action) :
    ended (step s action) g := by
  cases action with
  | claim p =>
    simp only [step, acquire]
    split
    · exact Or.inl (Nat.lt_succ_of_le (old.elim Nat.le_of_lt (fun h => Nat.le_of_eq h.1)))
    · exact old
  | relinquish h =>
    simp only [step, giveUp]
    split
    · exact old.imp id fun h => ⟨h.1, rfl⟩
    · exact old
  | grant p allowed =>
    rcases old with lt | ⟨eq, none⟩
    · exact Or.inl lt
    · exact Or.inr ⟨eq, by simp [step, setGrant, none]⟩
  | write h w chain k =>
    simp only [step, report]
    split <;> exact old

theorem neverRevived {s : State} {h : Handle} (old : ended s h.generation)
    (future : List Action) : current (future.foldl step s) h = false := by
  induction future generalizing s with
  | nil =>
    rcases old with lt | ⟨_, none⟩
    · simp [current, Nat.ne_of_gt lt]
    · simp [current, none]
  | cons a rest ih => exact ih (persists old a)

theorem handoff {s : State} {h : Handle} (ok : current s h = true) (future : List Action) :
    current (future.foldl step (giveUp s h)) h = false ∧
    current (future.foldl step (setGrant s h.actor false)) h = false := by
  have facts := ok
  simp [current] at facts
  constructor <;> apply neverRevived <;> right <;>
    simp [giveUp, setGrant, ok, facts.1.1, facts.1.2]

end Ownership
