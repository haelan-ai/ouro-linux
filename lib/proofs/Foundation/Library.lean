-- SPDX-License-Identifier: MPL-2.0

import Foundation.Definitions

/- An ordered batch is staged against a private catalog. An external
   reference needs a complete authorized reading of that edition.
   The host supplies that judgment in read and category checks in valid. -/
namespace Library
open Definitions

structure Policy where
  grants : Grants
  valid : Catalog → Proposal → Bool

def gate (policy : Policy) (batch : List Proposal) (c : Catalog) (p : Proposal) : Bool :=
  accepts policy.grants c p && policy.valid c p &&
    p.uses.all fun k => batch.any (fun q => q.key == k) || policy.grants.read p.author k

def ready (policy : Policy) (batch : List Proposal) (c : Catalog) : List Proposal → Bool
  | [] => true
  | p :: rest => gate policy batch c p && ready policy batch (submit policy.grants c p) rest

def acceptedBatch (policy : Policy) (c : Catalog) (batch : List Proposal) :=
  !batch.isEmpty && ready policy batch c batch

def publish (policy : Policy) (c : Catalog) (batch : List Proposal) :=
  if acceptedBatch policy c batch then run policy.grants c batch else c

variable {policy : Policy} {c : Catalog} {batch : List Proposal}

/-- Successful publication requires every writer grant and every
    external reading. Local references still pass the ordered intake. -/
theorem preconditions {rest : List Proposal} (ok : ready policy batch c rest = true)
    {p : Proposal} (member : p ∈ rest) :
    policy.grants.publish p.author p.key = true ∧
    ∀ k ∈ p.uses, (∀ q ∈ batch, q.key ≠ k) → policy.grants.read p.author k = true := by
  induction rest generalizing c with
  | nil => contradiction
  | cons head tail ih =>
    rw [ready, Bool.and_eq_true] at ok
    rcases List.mem_cons.mp member with same | later
    · subst head
      have pass := ok.1
      simp only [gate, Bool.and_eq_true, List.all_eq_true] at pass
      refine ⟨((accepted ..).mp pass.1.1).1, ?_⟩
      intro k used external
      rcases Bool.or_eq_true_iff.mp (pass.2 k used) with localUse | read
      · obtain ⟨q, inside, eq⟩ := List.any_eq_true.mp localUse
        exact absurd (eq_of_beq eq) (external q inside)
      · exact read
    · exact ih ok.2 later

theorem atomic (refused : acceptedBatch policy c batch = false) : publish policy c batch = c := by
  simp [publish, refused]

theorem missingGrant {p : Proposal} (member : p ∈ batch)
    (missing : policy.grants.publish p.author p.key = false) : publish policy c batch = c := by
  unfold publish
  split
  · rename_i ok
    have present := (preconditions (Bool.and_eq_true_iff.mp ok).2 member).1
    simp [missing] at present
  · rfl

theorem missingReading {p : Proposal} (member : p ∈ batch) {k : Key} (used : k ∈ p.uses)
    (external : ∀ q ∈ batch, q.key ≠ k) (missing : policy.grants.read p.author k = false) :
    publish policy c batch = c := by
  unfold publish
  split
  · rename_i ok
    have present := (preconditions (Bool.and_eq_true_iff.mp ok).2 member).2 k used external
    simp [missing] at present
  · rfl

theorem immutable {k : Key} {e : Entry} (found : lookup c k = some e) :
    lookup (publish policy c batch) k = some e := by
  unfold publish
  split
  · exact preserved _ _ _ found
  · exact found

theorem orderedBatch (prior : Ordered c) : Ordered (publish policy c batch) := by
  unfold publish
  split
  · exact ordered _ _ prior
  · exact prior

/-- Every entry in a successful batch advances the catalog by one.
    In particular, accepting an empty prefix and dropping the rest fails this test. -/
theorem complete {rest : List Proposal} (ok : ready policy batch c rest = true) :
    (run policy.grants c rest).length = c.length + rest.length := by
  induction rest generalizing c with
  | nil => simp [run]
  | cons p ps ih =>
    rw [ready, Bool.and_eq_true] at ok
    have yes := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp ok.1).1).1
    change (run policy.grants (submit policy.grants c p) ps).length = _
    rw [ih ok.2]
    simp [submit, yes]
    omega

end Library
