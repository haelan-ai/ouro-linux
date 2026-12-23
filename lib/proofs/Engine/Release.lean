-- SPDX-License-Identifier: MPL-2.0

import Foundation.Library
import Foundation.Systems

/- The approving party supplies the comparison with the expected
   measurement and a policy for publication. Neither comes from the
   definitions that the release proposes to install. -/
namespace Release
open Definitions

structure Plan where
  libraries : List (List Proposal)
  participants : List (Nat × List Systems.Right)

structure Boot where
  catalog : Catalog
  grants : Systems.World

/-- A later library sees an earlier one only if that whole batch passed. -/
def compose (policy : Library.Policy) (c : Catalog) : List (List Proposal) → Option Catalog
  | [] => some c
  | batch :: rest =>
    if Library.acceptedBatch policy c batch then
      compose policy (Library.publish policy c batch) rest
    else none

/-- The steward already exists. An initial enrollment cannot replace it
    or take over another participant's name. -/
def enroll (steward : Nat) (seen : List Nat) :
    List (Nat × List Systems.Right) → Option Systems.World
  | [] => some []
  | (p, rights) :: rest => do
    if p == steward || seen.contains p then none else
      let others ← enroll steward (p :: seen) rest
      return rights.map (Systems.Fact.grant p) ++ others

def launch (policy : Library.Policy) (base : Catalog) (plan : Plan) (steward : Nat)
    (measured : Bool) (valid : Catalog → Bool) : Option Boot := do
  if !measured then none else
    let c ← compose policy base plan.libraries
    if !valid c then none else
      let w ← enroll steward [] plan.participants
      return ⟨c, w⟩

/-- Successful composition preserves every earlier binding and requires
    a grant on every added edition, at any depth in the list. -/
theorem composed {policy : Library.Policy} {c out : Catalog} {batches : List (List Proposal)}
    (ok : compose policy c batches = some out) :
    (∀ k e, lookup c k = some e → lookup out k = some e) ∧
    (∀ batch ∈ batches, ∀ p ∈ batch, policy.grants.publish p.author p.key = true) := by
  induction batches generalizing c with
  | nil =>
    simp [compose] at ok
    subst out
    simp
  | cons batch rest ih =>
    rw [compose] at ok
    split at ok
    · rename_i approved
      obtain ⟨stable, granted⟩ := ih ok
      refine ⟨fun k e existsAt => stable k e (Library.immutable existsAt), ?_⟩
      intro items member p written
      rcases List.mem_cons.mp member with same | later
      · subst items
        exact (Library.preconditions (Bool.and_eq_true_iff.mp approved).2 written).1
      · exact granted items later p written
    · contradiction

theorem enrollment {steward : Nat} {seen : List Nat}
    {people : List (Nat × List Systems.Right)} {w : Systems.World}
    (ok : enroll steward seen people = some w) :
    ∀ p r, Systems.Fact.grant p r ∈ w ↔ ∃ rights, (p, rights) ∈ people ∧ r ∈ rights := by
  induction people generalizing seen w with
  | nil =>
    simp [enroll] at ok
    subst w
    simp
  | cons pair rest ih =>
    rcases pair with ⟨actor, grants⟩
    rw [enroll] at ok
    split at ok
    · contradiction
    · cases h : enroll steward (actor :: seen) rest with
      | none => simp [h] at ok
      | some later =>
        simp [h] at ok
        subst w
        intro p r
        simp [ih h, or_and_right, exists_or, eq_comm]
        apply or_congr_left
        constructor
        · rintro ⟨member, same⟩
          exact ⟨grants, ⟨same, rfl⟩, member⟩
        · rintro ⟨_, ⟨same, rfl⟩, member⟩
          exact ⟨member, same⟩

theorem checked {policy : Library.Policy} {base : Catalog} {plan : Plan} {steward : Nat}
    {measured : Bool} {valid : Catalog → Bool} {boot : Boot}
    (ok : launch policy base plan steward measured valid = some boot) :
    measured = true ∧ valid boot.catalog = true ∧
    compose policy base plan.libraries = some boot.catalog ∧
    enroll steward [] plan.participants = some boot.grants := by
  cases measured with
  | false => simp [launch] at ok
  | true =>
    cases h : compose policy base plan.libraries with
    | none => simp [launch, h] at ok
    | some c =>
      cases v : valid c with
      | false => simp [launch, h, v] at ok
      | true =>
        cases e : enroll steward [] plan.participants with
        | none => simp [launch, h, e] at ok
        | some w =>
          simp [launch, h, v, e] at ok
          subst boot
          simp [v]

end Release
