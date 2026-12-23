-- SPDX-License-Identifier: MPL-2.0

/- A type includes its namespace and facet. A document may omit its name.
   The stored address has a concrete ID in either case. This model starts
   after parsing and before any check of the publisher's authority. -/
namespace Document

structure Id where
  typeName : String
  name : Option String
  reserved : name ≠ some "default"
  deriving DecidableEq

def key (d : Id) : String × String := (d.typeName, d.name.getD "default")

-- The unnamed slot cannot collide with a named sibling.
theorem sameSlot (a b : Id) :
    key a = key b ↔ a.typeName = b.typeName ∧ a.name = b.name := by
  rcases a with ⟨ta, _ | a, ha⟩ <;> rcases b with ⟨tb, _ | b, hb⟩ <;>
    simp [key] <;> grind

theorem uniqueSpelling {a b : Id} (eq : key a = key b) : a = b := by
  obtain ⟨t, n⟩ := (sameSlot a b).mp eq
  cases a
  cases b
  simp_all

end Document
