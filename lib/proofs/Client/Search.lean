-- SPDX-License-Identifier: MPL-2.0

/- One location stands for an address, revision or historical identity,
   and scalar path. The host supplies disclosure and literal comparison.
   The page never contains a raw value or a capability to read one. -/
namespace Search

structure Row where
  location : Nat
  historical : Bool
  readable : Bool
  historyGrant : Bool
  projected : Option String

structure Query where
  select : Nat → Bool
  exact : Option String
  literal : String → Bool

def disclose (r : Row) : Option (Nat × String) := do
  guard (r.readable && (!r.historical || r.historyGrant))
  let v ← r.projected
  return (r.location, v)

def matchesQuery (q : Query) (v : Nat × String) : Bool :=
  q.select v.1 && (q.exact.isNone || q.exact == some v.2) && q.literal v.2

def hits (q : Query) (rows : List Row) : List Nat :=
  ((rows.filterMap disclose).filter (matchesQuery q)).map Prod.fst

def page (q : Query) (rows : List Row) (skip limit : Nat) : List Nat × Bool :=
  let rest := (hits q rows).drop skip
  (rest.take limit, decide (limit < rest.length))

theorem sameDisclosure (q : Query) (left right : List Row) (skip limit : Nat)
    (h : left.filterMap disclose = right.filterMap disclose) :
    page q left skip limit = page q right skip limit := by
  simp [page, hits, h]

theorem hiddenInsertion (q : Query) (pre post : List Row) (r : Row) (skip limit : Nat)
    (h : disclose r = none) :
    page q (pre ++ r :: post) skip limit = page q (pre ++ post) skip limit := by
  apply sameDisclosure
  simp [h]

theorem noHistoricalGrant (r : Row) (old : r.historical = true)
    (denied : r.historyGrant = false) : disclose r = none := by
  simp [disclose, old, denied, guard]

theorem masked (r : Row) (h : r.projected = none) : disclose r = none := by
  simp [disclose, h, guard, bind, Option.bind]
  <;> split <;> rfl

theorem provenance (q : Query) (rows : List Row) (skip limit k : Nat)
    (hit : k ∈ (page q rows skip limit).1) :
    ∃ r ∈ rows, ∃ v, disclose r = some (k,v) ∧ matchesQuery q (k,v) = true := by
  have found : k ∈ hits q rows :=
    List.mem_of_mem_drop (List.mem_of_mem_take hit)
  obtain ⟨⟨i,v⟩, ok, eq⟩ := List.mem_map.mp found
  change i = k at eq
  subst i
  obtain ⟨visible, matched⟩ := List.mem_filter.mp ok
  obtain ⟨r, member, shown⟩ := List.mem_filterMap.mp visible
  exact ⟨r, member, v, shown, matched⟩

theorem bounded (q : Query) (rows : List Row) (skip limit : Nat) :
    (page q rows skip limit).1.length ≤ limit := by
  simp [page]
  omega

theorem continuation (q : Query) (rows : List Row) (skip limit : Nat) :
    (page q rows skip limit).2 = true ↔ skip + limit < (hits q rows).length := by
  simp [page]
  omega

-- A completed generation can be reused only if the writer neither
-- started a replacement nor left a write in progress.
def reusable (before after : Nat) : Bool :=
  before % 2 == 0 && before == after

theorem stable (a b : Nat) (ok : reusable a b = true) : a = b ∧ b % 2 = 0 := by
  simp [reusable] at ok
  exact ⟨ok.2, ok.2 ▸ ok.1⟩

end Search
