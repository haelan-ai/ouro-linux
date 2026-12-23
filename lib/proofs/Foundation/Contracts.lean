-- SPDX-License-Identifier: MPL-2.0

import Foundation.Library
import Foundation.Systems

/- Bind the exact version of a facet to a behavior. The vocabulary and
   grants are independent inputs. An extension may add previously unknown
   terms. It cannot change the interpretation of an existing edition. -/
namespace Contracts
open Definitions

inductive Behavior where
  | configuration | request | observation | secret
  deriving DecidableEq

structure Schema where
  facet : Key
  required : Behavior

abbrev Interpreter := Proposal → Option Behavior

def binds (interpret : Interpreter) (c : Catalog) (s : Schema) : Bool :=
  match lookup c s.facet with
  | none => false
  | some term => decide (interpret term.written = some s.required)

theorem unique {c : Catalog} {interpret : Interpreter} {x y : Schema}
    (same : x.facet = y.facet) (a : binds interpret c x = true) (b : binds interpret c y = true) :
    x.required = y.required := by
  unfold binds at a b
  rw [same] at a
  cases h : lookup c y.facet with
  | none => simp [h] at a
  | some e =>
    simp [h] at a b
    exact Option.some.inj (a.symm.trans b)

theorem stableBinding {c : Catalog} {interpret : Interpreter} {s : Schema}
    (active : binds interpret c s = true) (policy : Library.Policy) (batch : List Proposal) :
    binds interpret (Library.publish policy c batch) s = true := by
  unfold binds at active ⊢
  cases h : lookup c s.facet with
  | none => simp [h] at active
  | some e =>
    rw [Library.immutable h]
    simpa [h] using active

/-- A schema tells us which term gives a field its meaning. This is an
    internal lookup. Disclosing the answer requires separate grants. -/
def meaning (c : Catalog) (layout : Key → String → Option Key) (subject : Key)
    (field : String) : Option Entry := do
  let _ ← lookup c subject
  let term ← layout subject field
  lookup c term

/-- A definition may explain one of its own fields. With the admitted
    layout held fixed, that interpretation survives arbitrary later batches.
    There is still no path back to itself through admission prerequisites. -/
theorem recursiveDescription {c : Catalog} (ordered : Ordered c)
    {layout : Key → String → Option Key} {subject : Key} {field : String} {entry : Entry}
    (existsAt : lookup c subject = some entry) (self : layout subject field = some subject)
    (batches : List (Library.Policy × List Proposal)) :
    let later := batches.foldl (fun current b => Library.publish b.1 current b.2) c
    meaning later layout subject field = some entry ∧ ¬ Follows later subject subject := by
  induction batches generalizing c with
  | nil =>
    constructor
    · simp [meaning, existsAt, self]
    · intro path
      obtain ⟨a, b, ka, kb, lt⟩ := earlier ordered path
      have same := Option.some.inj (ka.symm.trans kb)
      subst b
      exact Nat.lt_irrefl _ lt
  | cons batch rest ih =>
    exact ih (Library.orderedBatch ordered) (Library.immutable existsAt)

namespace Example
private def root : Key := ⟨"foundation", "fact", 2⟩
private def explanation : Key := ⟨"foundation", "explanation", 1⟩
private def first : Proposal := ⟨"release", root, "An attribute.", []⟩
private def second : Proposal := ⟨"release", explanation, "An account of a meaning.", [root]⟩
private def layout (_ : Key) (field : String) :=
  if field == "description" then some explanation else none
private def release : Grants where
  publish who key := who == "release" && (key == root || key == explanation)
  read _ _ := false

/-- The schema can point back to the explanation. Putting the same
    reference in the entry's prerequisite list prevents admission. -/
theorem explanationWorks :
    meaning (run release [] [first, second]) layout explanation "description" =
      some ⟨second, 1⟩ ∧
    lookup (run release [] [first, {second with uses := [explanation]}]) explanation = none :=
  by decide +kernel
end Example

/-- Publishing definition records contributes entries, descriptions and
    links. These forms cannot encode a grant. -/
inductive Description where
  | entry (k : Foundation.Key)
  | reference (a b : Foundation.Key)
  | field (k : Foundation.Key) (value : Bool)

def fact : Description → Systems.Fact
  | .entry k => .entry k
  | .reference a b => .member a b
  | .field k v => .report k v

/-- Map all descriptive links to edges for this argument. Even that
    overestimate of navigable links leaves all existing grants intact. -/
theorem authority (before : Systems.World) (added : List Description)
    (chain : Systems.Chain) (right : Systems.Right) :
    Systems.allows (added.map fact ++ before) chain right = Systems.allows before chain right := by
  have unchanged (p : Nat) : Systems.Fact.grant p right ∉ added.map fact := by
    intro member
    obtain ⟨d,_,eq⟩ := List.mem_map.mp member
    cases d <;> contradiction
  apply Bool.eq_iff_iff.mpr
  simp [Systems.eachGrant, unchanged]

/-- The interpreter supplies all required value, schema, term and link
    rights for one field. No participant may skip an intermediate check. -/
def sample (w : Systems.World) (chain : Systems.Chain) (required : List Systems.Right)
    (value : Nat) : Option Nat :=
  if required.all (Systems.allows w chain) then some value else none

theorem confidential {w : Systems.World} {chain : Systems.Chain} {required : List Systems.Right}
    {right : Systems.Right} {p : Nat} (needed : right ∈ required)
    (acting : p ∈ chain) (missing : Systems.Fact.grant p right ∉ w) (value : Nat) :
    sample w chain required value = none := by
  unfold sample
  split
  · rename_i ok
    exact False.elim (missing ((Systems.eachGrant.mp (List.all_eq_true.mp ok right needed)).2 p acting))
  · rfl

end Contracts
