-- SPDX-License-Identifier: MPL-2.0
/- Model one immutable archive. A key represents a scoped address.
   A value includes every field, so changing a field changes the entry.
   The host supplies the disclosure predicate and the two scalar tests. -/
namespace Archive

structure Entry where
  key : Nat
  value : String
  deriving DecidableEq

structure Snapshot where
  source : String
  rows : List Entry
  deriving DecidableEq

def publish (old next : Snapshot) : Option Snapshot :=
  if next.source = old.source ∧ next.rows.take old.rows.length = old.rows
    then some next else none

theorem idempotent (s : Snapshot) : publish s s = some s := by
  simp [publish]

theorem extensionAccepted (s : Snapshot) (more : List Entry) :
    publish s ⟨s.source, s.rows ++ more⟩ = some ⟨s.source, s.rows ++ more⟩ := by
  simp [publish]

theorem preservesPrefix (old next result : Snapshot)
    (h : publish old next = some result) :
    result.source = old.source ∧ ∃ more, result.rows = old.rows ++ more := by
  unfold publish at h
  split at h
  · rename_i ok
    cases h
    refine ⟨ok.1, next.rows.drop old.rows.length, ?_⟩
    exact (List.take_append_drop old.rows.length next.rows).symm.trans
      (by rw [ok.2])
  · contradiction

def visible (allow : Nat → Bool) (rows : List Entry) : List Entry :=
  rows.filter (fun r => allow r.key)

def search (allow : Nat → Bool) (exact literal : Entry → Bool)
    (rows : List Entry) (skip limit : Nat) : List Nat × Bool :=
  let hits := (visible allow rows).filter (fun r => exact r && literal r)
  let rest := hits.drop skip
  ((rest.take limit).map Entry.key, decide (limit < rest.length))

def read (allow : Nat → Bool) (rows : List Entry) (k : Nat) : Option Entry :=
  if allow k then rows.find? (fun r => r.key == k) else none

theorem revoked (allow : Nat → Bool) (rows : List Entry) (k : Nat)
    (h : allow k = false) : read allow rows k = none := by simp [read, h]

theorem privateInsertion (allow : Nat → Bool) (a b : List Entry) (x : Entry)
    (h : allow x.key = false) :
    visible allow (a ++ x :: b) = visible allow (a ++ b) := by
  simp [visible, h]

theorem privatePage (allow : Nat → Bool) (exact literal : Entry → Bool)
    (a b : List Entry) (x : Entry) (h : allow x.key = false) (skip limit : Nat) :
    search allow exact literal (a ++ x :: b) skip limit =
    search allow exact literal (a ++ b) skip limit := by
  simp only [search, privateInsertion allow a b x h]

theorem sameRecord (allow : Nat → Bool) (exact literal : Entry → Bool)
    (rows : List Entry) (skip limit k : Nat)
    (h : k ∈ (search allow exact literal rows skip limit).1) :
    ∃ r ∈ rows, r.key = k ∧ allow r.key = true ∧ exact r = true ∧ literal r = true := by
  obtain ⟨r, mem, key⟩ := List.mem_map.mp h
  obtain ⟨vis, matched⟩ := List.mem_filter.mp
    (List.mem_of_mem_drop (List.mem_of_mem_take mem))
  obtain ⟨member, permitted⟩ := List.mem_filter.mp vis
  exact ⟨r, member, key, permitted, Bool.and_eq_true_iff.mp matched⟩

-- A context window starts at a disclosed anchor. In particular a hidden
-- predecessor cannot change which visible key precedes it.
def neighbors (allow : Nat → Bool) (before : List Entry) (anchor : Entry)
    (after : List Entry) : Option (Option Entry × Option Entry) :=
  if allow anchor.key then
    some ((visible allow before).getLast?, (visible allow after).head?)
  else none

theorem privateNeighbor (allow : Nat → Bool) (a b c : List Entry) (anchor x : Entry)
    (h : allow x.key = false) :
    neighbors allow (a ++ x :: b) anchor c = neighbors allow (a ++ b) anchor c ∧
    neighbors allow c anchor (a ++ x :: b) = neighbors allow c anchor (a ++ b) := by
  simp only [neighbors, privateInsertion allow a b x h, and_self]

end Archive
