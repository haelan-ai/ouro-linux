-- SPDX-License-Identifier: MPL-2.0

import Engine.Ownership

/- One enrollment and one collection, at the instant of admission.
   The host authenticates the peer and never reuses an enrollment serial.
   We model exact equality of that evidence, not the transport producing it. -/
namespace Authority

structure Credential where
  name : Nat
  serial : Nat
  deriving DecidableEq

def recognizes (live : Option Credential) (presented : Credential) : Bool :=
  decide (live = some presented)

def withdraw (live : Option Credential) (presented : Credential) : Option Credential :=
  if recognizes live presented then none else live

theorem sameNameIsInsufficient {live old : Credential} (fresh : live.serial ≠ old.serial) :
    recognizes (some live) old = false ∧ withdraw (some live) old = some live := by
  have distinct : live ≠ old := fun h => fresh (congrArg Credential.serial h)
  simp [withdraw, recognizes, distinct]

theorem closed (live : Option Credential) (c : Credential) :
    recognizes (withdraw live c) c = false := by
  unfold withdraw
  split
  · simp [recognizes]
  · simp_all

/-- Check the identity in force now, then apply the existing ownership law. -/
def claim (live : Option Credential) (c : Credential) (s : Ownership.State) :=
  if recognizes live c then Ownership.acquire s c.name else (s, none)

theorem claimed {live : Option Credential} {c : Credential}
    {s next : Ownership.State} {h : Ownership.Handle}
    (ok : claim live c s = (next, some h)) :
    live = some c ∧ s.eligible c.name = true ∧ s.owner = none ∧
    h.actor = c.name ∧ h.generation = s.generation + 1 ∧
    Ownership.current next h = true ∧ next.eligible = s.eligible := by
  unfold claim at ok
  split at ok
  · rename_i known
    exact ⟨by simpa [recognizes] using known, Ownership.issued ok⟩
  · simp at ok

theorem closedCannotReclaim (live : Option Credential) (c : Credential) (s : Ownership.State) :
    claim (withdraw live c) c s = (s, none) := by simp [claim, closed]

/- Resolve each participant's reach relative to one target. A grant for
   an unrelated kind is absent. Broad reach includes namespace and global
   reads. Keep the original reaches until the behavior is known. -/
inductive Reach where
  | absent | broad | named
  deriving DecidableEq

def allows (secret : Bool) : Reach → Bool
  | .absent => false
  | .broad => !secret
  | .named => true

def delegated (secret : Bool) (chain : List Reach) : Bool :=
  !chain.isEmpty && chain.all (allows secret)

theorem eachParticipant {secret : Bool} {chain : List Reach} :
    delegated secret chain = true ↔
    chain ≠ [] ∧ ∀ reach ∈ chain, allows secret reach = true := by
  cases chain <;> simp [delegated]

theorem noAmplification {secret : Bool} {chain limits : List Reach}
    (nonempty : chain ≠ []) (ok : delegated secret (chain ++ limits) = true) :
    delegated secret chain = true := by
  exact eachParticipant.mpr ⟨nonempty, fun r mem =>
    (eachParticipant.mp ok).2 r (List.mem_append_left _ mem)⟩

theorem explicitSecret {chain : List Reach} (ok : delegated true chain = true) :
    ∀ r ∈ chain, r = .named := by
  intro r mem
  have grant := (eachParticipant.mp ok).2 r mem
  cases r <;> simp_all [allows]

/-- A host can recognize a local entitlement for the immediate actor.
    It cannot use that entitlement on behalf of the other participants. -/
def withOwner (owns secret : Bool) (actor : Reach) (limits : List Reach) : Bool :=
  delegated secret ((if owns then Reach.named else actor) :: limits)

theorem ownerCannotLend {owns secret : Bool} {actor : Reach} {limits : List Reach}
    (ok : withOwner owns secret actor limits = true) :
    ∀ r ∈ limits, allows secret r = true := by
  unfold withOwner at ok
  exact fun r mem => (eachParticipant.mp ok).2 r (List.mem_cons_of_mem _ mem)

/-- Even a result with the right address and writer must belong to
    the original acquisition before the request can claim it for cleanup. -/
def belongs (s : Ownership.State) (h : Ownership.Handle) (matchesResult : Bool) : Bool :=
  matchesResult && Ownership.current s h

theorem noInheritance {s : Ownership.State} {h : Ownership.Handle}
    (active : Ownership.current s h = true) (future : List Ownership.Action)
    (matchesResult : Bool) :
    belongs (future.foldl Ownership.step (Ownership.giveUp s h)) h matchesResult = false ∧
    belongs (future.foldl Ownership.step (Ownership.setGrant s h.actor false)) h matchesResult = false := by
  obtain ⟨left, right⟩ := Ownership.handoff active future
  simp [belongs, left, right]

/-- A textual intersection that simply kept the narrower spelling
    would turn a refused secret read into an authorized one. -/
example : delegated true [.broad, .named] = false ∧
    delegated true [.named] = true := by decide

end Authority
