-- SPDX-License-Identifier: MPL-2.0

/- A source may be absent, invalidated, replaced or explicit. Each row is
   already visible. Route identity is the entire collection, including its
   namespace. A new timestamp is evidence of a report, not proof of an
   effect in the physical world. -/
namespace Observations

def accepts (declared : Option Nat) (row : Nat) (old now : Option Nat) : Bool :=
  decide (declared = some row ∧ now ≠ none ∧ old ≠ now)

theorem exactTarget (d : Option Nat) (r : Nat) (a b : Option Nat) :
    accepts d r a b = true ↔ d = some r ∧ b ≠ none ∧ a ≠ b := by
  simp [accepts]

theorem replay (d : Option Nat) (r : Nat) (a : Option Nat) :
    accepts d r a a = false := by simp [accepts]

theorem replacement {d : Option Nat} {r : Nat} (gone : d ≠ some r) (a b : Option Nat) :
    accepts d r a b = false := by simp [accepts, gone]

theorem transport (f : Nat → Nat) (inj : ∀ x y, f x = f y → x = y)
    (d : Option Nat) (r : Nat) (a b : Option Nat) :
    accepts (d.map f) (f r) a b = accepts d r a b := by
  have eq (x y : Nat) : f x = f y ↔ x = y := ⟨inj x y, fun h => congrArg f h⟩
  cases d <;> simp [accepts, eq]

-- Selecting a target requires the source and the target to be in the
-- signed writer grant. Either can use a separate connection.
def bind (grant : Nat → Prop) (source target : Nat) : Prop :=
  grant source ∧ grant target ∧ target ≠ source

theorem noExpansion (grant : Nat → Prop) (r : Nat) :
    (grant r ∨ ∃ s, bind grant s r) ↔ grant r := by
  exact ⟨fun h => h.elim id (fun ⟨_, hx⟩ => hx.2.1), Or.inl⟩

#print axioms exactTarget
#print axioms replay
#print axioms replacement
#print axioms transport
#print axioms noExpansion
end Observations
