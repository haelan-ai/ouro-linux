-- SPDX-License-Identifier: MPL-2.0

/- Each key denotes an entire address, including its version, facet and
   ID. The contract is the publication kept with a trusted row. Names
   and contracts are independent. This models new snapshots only. -/
namespace Continuity

structure Evidence where
  key : Nat
  contract : Nat
  value : Nat

structure Claim where
  key : Nat
  contract : Nat
  persistent : Bool
  valid : Bool

def agrees (e : Evidence) (c : Claim) : Prop :=
  e.key = c.key ∧ e.contract = c.contract ∧ c.persistent = true ∧ c.valid = true

instance (e : Evidence) (c : Claim) : Decidable (agrees e c) := by
  unfold agrees
  infer_instance

def restore (e : Evidence) (c : Claim) (live : Option Nat) : Option Nat :=
  live.or (if agrees e c then some e.value else none)

theorem admissible (e : Evidence) (c : Claim) (value : Nat) :
    restore e c none = some value ↔ agrees e c ∧ e.value = value := by
  by_cases h : agrees e c <;> simp [restore, h]

theorem newer (e : Evidence) (c : Claim) (v : Nat) :
    restore e c (some v) = some v := by simp [restore]

theorem neverRelabel {e : Evidence} {c : Claim} (changed : c.contract ≠ e.contract) :
    restore e c none = none := by
  simp [restore, agrees, Ne.symm changed]

-- Once a row is present, replaying any number of boot offers, even
-- under other contracts, cannot replace it. Fresh writes are separate.
def replay (live : Option Nat) : List (Evidence × Claim) → Option Nat
  | [] => live
  | (e, c) :: rest => replay (restore e c live) rest

theorem keepsLive (v : Nat) (offers : List (Evidence × Claim)) :
    replay (some v) offers = some v := by
  induction offers with
  | nil => rfl
  | cons pair _ ih => rcases pair with ⟨e, c⟩; simpa [replay, newer] using ih

theorem trace (offers : List (Evidence × Claim)) (v : Nat)
    (h : replay none offers = some v) :
    ∃ e c, (e, c) ∈ offers ∧ agrees e c ∧ e.value = v := by
  induction offers with
  | nil => simp [replay] at h
  | cons pair rest ih =>
    rcases pair with ⟨e, c⟩
    simp only [replay] at h
    cases selected : restore e c none with
    | none =>
      rw [selected] at h
      obtain ⟨a, b, mem, ok⟩ := ih h
      exact ⟨a, b, List.mem_cons_of_mem _ mem, ok⟩
    | some w =>
      rw [selected, keepsLive] at h
      exact ⟨e, c, List.mem_cons_self, (admissible e c v).mp (selected.trans h)⟩

-- A declaration is charged once per collection. Any eviction decision
-- may drop rows. The surviving rows still require exactly their own
-- declarations. A group number denotes one immutable publication.
def retain (keep : Evidence → Bool) (rows : List Evidence) :=
  (rows.filter keep).map Evidence.contract

theorem coverage (keep : Evidence → Bool) (rows : List Evidence) (k : Nat) :
    k ∈ retain keep rows ↔ ∃ e ∈ rows, keep e = true ∧ e.contract = k := by
  simp only [retain, List.mem_map, List.mem_filter]
  constructor
  · exact fun ⟨e, ⟨m,h⟩, eq⟩ => ⟨e,m,h,eq⟩
  · exact fun ⟨e,m,h,eq⟩ => ⟨e,⟨m,h⟩,eq⟩

#print axioms admissible
#print axioms newer
#print axioms neverRelabel
#print axioms keepsLive
#print axioms trace
#print axioms coverage
end Continuity
