-- SPDX-License-Identifier: MPL-2.0

/- A release names the exact declarations that may participate. A row
   abstracts a name and its bytes, including bytes the parser ignores.
   We assume an authenticated manifest, faithful decoding, and equality
   of content identities whenever the host accepts a digest match. -/
namespace Inventory

structure Row where
  name : Nat
  user : Nat
  reads : Bool
  delegates : Bool
  valid : Bool := true
  variant : Nat := 0
  deriving DecidableEq

def check (approved files : List Row) : Option (List Row) :=
  if approved ≠ [] ∧ (approved.map Row.name).Nodup ∧
     (files.map Row.name).Nodup ∧ approved.all (files.contains ·) ∧
     files.all (approved.contains ·) ∧ files.all Row.valid
  then some files else none

theorem complete {approved files rows : List Row}
    (ok : check approved files = some rows) :
    rows = files ∧ approved ≠ [] ∧ (approved.map Row.name).Nodup ∧
    (rows.map Row.name).Nodup ∧ (∀ r, r ∈ rows ↔ r ∈ approved) ∧
    (∀ r ∈ rows, r.valid = true) := by
  unfold check at ok
  split at ok
  · rename_i h
    obtain ⟨ne, a, b, c, d, e⟩ := h
    cases ok
    simp only [List.all_eq_true, List.contains_iff_mem] at c d e
    exact ⟨rfl, ne, a, b, fun r => ⟨d r, c r⟩, e⟩
  · contradiction

/-- Participants sharing an identity contribute to the same set of rights. -/
def holds (rows : List Row) (user : Nat) (right : Row → Bool) : Bool :=
  rows.any fun r => r.user == user && right r

/-- Every retained right has a source and every approved right survives.
    This applies to any single right, even when several rows share a user. -/
theorem exact_rights {approved files rows : List Row}
    (ok : check approved files = some rows) (user : Nat) (right : Row → Bool) :
    holds rows user right = holds approved user right := by
  have same := (complete ok).2.2.2.2.1
  apply Bool.eq_iff_iff.mpr
  simp only [holds, List.any_eq_true, same]

/-- A missing declaration cannot be treated as an empty grant. -/
theorem missing {approved files : List Row} {r : Row}
    (expected : r ∈ approved) (absent : r ∉ files) :
    check approved files = none := by
  cases h : check approved files with
  | none => rfl
  | some rows =>
    obtain ⟨rfl, _, _, _, same, _⟩ := complete h
    exact False.elim (absent ((same r).mpr expected))

/- A pending operation records the evidence on which it depends.
   The store supplies the current instance of each source at reservation.
   A host must distinguish successive instances, even at the same address. -/
structure Pin where
  key : Nat
  serial : Nat
  deriving DecidableEq

def reserve (current : Nat → Option Nat) (sources : List Pin)
    (callerAllows scopeAllows : Bool) : Bool :=
  callerAllows && scopeAllows &&
    sources.all fun pin => current pin.key == some pin.serial

theorem exercise {current : Nat → Option Nat} {sources : List Pin} {caller scope : Bool}
    (ok : reserve current sources caller scope = true) :
    caller = true ∧ scope = true ∧ ∀ p ∈ sources, current p.key = some p.serial := by
  simpa only [reserve, Bool.and_eq_true, List.all_eq_true, beq_iff_eq, and_assoc] using ok

theorem stale {current : Nat → Option Nat} {sources : List Pin} {p : Pin}
    (used : p ∈ sources) (changed : current p.key ≠ some p.serial)
    (caller scope : Bool) : reserve current sources caller scope = false := by
  cases h : reserve current sources caller scope with
  | false => rfl
  | true => exact False.elim (changed ((exercise h).2.2 p used))

/-- Adding a required source may restrict a submission. It cannot expand it. -/
theorem narrow {current : Nat → Option Nat} {before more : List Pin} {caller scope : Bool}
    (accepted : reserve current (before ++ more) caller scope = true) :
    reserve current before caller scope = true := by
  obtain ⟨a, b, pins⟩ := exercise accepted
  simp only [reserve, a, b, Bool.true_and, List.all_eq_true, beq_iff_eq]
  exact fun p h => pins p (List.mem_append_left more h)

end Inventory
