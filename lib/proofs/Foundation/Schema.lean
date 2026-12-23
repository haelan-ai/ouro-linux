-- SPDX-License-Identifier: MPL-2.0

import Foundation.Library

/- The table of contents of a language is data too. A publisher may
   append entries after the exact standard prelude. The host decides
   authorization independently. Library checks ordering and collisions. -/
namespace Schema
open Definitions

def bootstrap (standard batch : List Proposal) (policy : Library.Policy) : Option Catalog :=
  if batch.take standard.length = standard ∧ Library.acceptedBatch policy [] batch = true then
    some (Library.publish policy [] batch)
  else none

theorem seedIntact {seed batch : List Proposal} {p : Library.Policy} {c : Catalog}
    (h : bootstrap seed batch p = some c) :
    ∃ additions, batch = seed ++ additions := by
  unfold bootstrap at h
  split at h
  · rename_i valid
    exact ⟨batch.drop seed.length, by
      have parts := List.take_append_drop seed.length batch
      rw [valid.1] at parts
      exact parts.symm⟩
  · contradiction

theorem invalidBatchCannotStart (seed batch : List Proposal) (p : Library.Policy)
    (h : Library.acceptedBatch p [] batch = false) :
    bootstrap seed batch p = none := by
  simp [bootstrap, h]

/-- Even a declaration of a law must have a publishing grant.
    An unchanged prelude alone is insufficient. -/
theorem bootstrapRequiresGrant {seed batch : List Proposal} {policy : Library.Policy}
    {c : Catalog} (started : bootstrap seed batch policy = some c)
    {entry : Proposal} (member : entry ∈ batch) :
    policy.grants.publish entry.author entry.key = true := by
  unfold bootstrap at started
  split at started
  · rename_i ok
    have accepted := ok.2
    rw [Library.acceptedBatch, Bool.and_eq_true] at accepted
    exact (Library.preconditions accepted.2 member).1
  · contradiction

/- These are the facts needed by a consumer of a cumulative count.
   The lookup is already restricted to the terms that this writer can
   follow. The role of an operation comes from its intake. -/
inductive Role where
  | observation | request
  deriving DecidableEq

inductive Term where
  | facet (role : Role)
  | unit (quantity : Key)
  | quantity (nature : Key)
  | measurement
  | fact
  deriving DecidableEq

abbrev Lookup := Key → Option Term

structure Description where
  facet : Key
  role : Role
  nature : Key
  unit : Key
  fields : List String

def count : Key := ⟨"foundation","count",1⟩
def measurement : Key := ⟨"foundation","measurement",1⟩

def resolves (read : Lookup) (d : Description) : Prop :=
  read d.facet = some (.facet d.role) ∧
  read d.nature = some .measurement ∧
  read d.unit = some (.unit count) ∧
  read count = some (.quantity measurement) ∧
  read measurement = some .measurement ∧
  d.fields.Nodup

instance (read : Lookup) (d : Description) : Decidable (resolves read d) := by
  unfold resolves
  infer_instance

theorem missingParent (read : Lookup) (d : Description)
    (h : read count = none ∨ read measurement = none) : ¬ resolves read d := by
  intro ok
  rcases h with absent | absent
  · rw [ok.2.2.2.1] at absent
    contradiction
  · rw [ok.2.2.2.2.1] at absent
    contradiction

theorem sameRole {read : Lookup} {a b : Description}
    (same : a.facet = b.facet) (ha : resolves read a) (hb : resolves read b) :
    a.role = b.role := by
  have eq := ha.1
  rw [same, hb.1] at eq
  exact (Term.facet.inj (Option.some.inj eq)).symm

/- A writer and a description must both be present. An available
   description alone can never displace the current owner. -/
def claim (read : Lookup) (d : Description) (owner : Option Nat) (writer : Nat) : Option Nat :=
  if resolves read d ∧ owner = none then some writer else owner

/-- A missing reference or a contradictory binding leaves the slot
    untouched, even if no writer had claimed it before. -/
theorem refusalPreservesOwner {read : Lookup} {d : Description}
    (bad : ¬ resolves read d) (owner : Option Nat) (writer : Nat) :
    claim read d owner writer = owner := by
  simp [claim, bad]

theorem occupied (read : Lookup) (d : Description) (current proposed : Nat) :
    claim read d (some current) proposed = some current := by
  simp [claim]

theorem won {read : Lookup} {d : Description} {writer : Nat}
    (h : claim read d none writer = some writer) : resolves read d := by
  unfold claim at h
  split at h
  · rename_i ok
    exact ok.1
  · contradiction

end Schema
