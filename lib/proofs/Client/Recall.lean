-- SPDX-License-Identifier: MPL-2.0
/- A passage key stands for the scoped address. The projection includes
   the entire scalar, so equality models a successful binding check.
   A scoring pass can select and reorder indices however it likes. -/
namespace Recall

structure Passage where
  source : String
  key : Nat
  version : Option Nat
  field : String
  scalar : String
  first : Nat
  past : Nat
  deriving DecidableEq

-- Any sequence of cuts at character boundaries retains all separators.
def splitAtCuts (text : List Char) : List Nat → List (List Char)
  | [] => [text]
  | n :: rest => text.take n :: splitAtCuts (text.drop n) rest

theorem lossless (text : List Char) (cuts : List Nat) :
    (splitAtCuts text cuts).flatten = text := by
  induction cuts generalizing text with
  | nil => simp [splitAtCuts]
  | cons n rest ih => simp [splitAtCuts, ih]

abbrev Order := (rows : List Passage) → List (Fin rows.length)

def select (rank : Order) (rows : List Passage) : List Passage :=
  (rank rows).map rows.get

theorem fromInput (rank : Order) (rows : List Passage) (p : Passage)
    (h : p ∈ select rank rows) : p ∈ rows := by
  obtain ⟨i, _, hit⟩ := List.mem_map.mp h
  rw [← hit]
  exact List.get_mem rows i

def result (allow : Nat → Bool) (chosen : Passage → Bool)
    (rank rerank : Order) (limit : Nat) (rows : List Passage) :=
  let disclosed := rows.filter (fun p => allow p.key && chosen p)
  (select rerank (select rank disclosed)).take limit

theorem onlyDisclosed (allow : Nat → Bool) (chosen : Passage → Bool)
    (rank rerank : Order) (limit : Nat) (rows : List Passage) (p : Passage)
    (h : p ∈ result allow chosen rank rerank limit rows) :
    p ∈ rows ∧ allow p.key = true ∧ chosen p = true := by
  unfold result at h
  obtain ⟨mem, ok⟩ := List.mem_filter.mp
    (fromInput rank _ p (fromInput rerank _ p (List.mem_of_mem_take h)))
  exact ⟨mem, Bool.and_eq_true_iff.mp ok⟩

theorem hiddenInsertion (allow : Nat → Bool) (chosen : Passage → Bool)
    (rank rerank : Order) (limit : Nat) (a b : List Passage) (x : Passage)
    (h : allow x.key = false) :
    result allow chosen rank rerank limit (a ++ x :: b) =
    result allow chosen rank rerank limit (a ++ b) := by
  simp [result, h]

theorem bounded (allow : Nat → Bool) (chosen : Passage → Bool)
    (rank rerank : Order) (limit : Nat) (rows : List Passage) :
    (result allow chosen rank rerank limit rows).length ≤ limit := by
  simp only [result, List.length_take]
  exact Nat.min_le_left _ _

def read (allow : Nat → Bool) (hit fresh : Passage) :=
  if allow hit.key ∧ hit = fresh then some fresh else none

theorem freshSource (allow : Nat → Bool) (hit fresh p : Passage)
    (h : read allow hit fresh = some p) :
    allow hit.key = true ∧ hit = fresh ∧ fresh = p := by
  unfold read at h
  split at h
  · rename_i ok
    exact ⟨ok.1, ok.2, Option.some.inj h⟩
  · contradiction

theorem revoked (allow : Nat → Bool) (hit fresh : Passage) (h : allow hit.key = false) :
    read allow hit fresh = none := by simp [read, h]

-- Each model identity stands for a complete embedding space.
structure Space where
  identity : Nat
  dimension : Nat

def compatible (q v : Space) : Bool :=
  decide (q.identity = v.identity ∧ q.dimension = v.dimension ∧
          1 ≤ q.dimension ∧ q.dimension ≤ 16384)

theorem sameSpace (q v : Space) (h : compatible q v = true) :
    q.identity = v.identity ∧ q.dimension = v.dimension ∧
    1 ≤ v.dimension ∧ v.dimension ≤ 16384 := by
  obtain ⟨id, dims, bound⟩ := of_decide_eq_true h
  exact ⟨id, dims, dims ▸ bound⟩

/- Index a projection, never the underlying population. Payloads stand
   for the words, pending status and vector of one complete occurrence.
   Equality of scalars abstracts the Rust full-scalar digest check. -/
namespace Index

structure Entry where
  passage : Passage
  model : Option Nat
  payload : Nat

abbrev Cache := Passage → Option Entry

def lookup (cache : Cache) (model : Option Nat) (p : Passage) : Option Nat :=
  (cache p).bind fun e =>
    if e.passage = p ∧ e.model = model then some e.payload else none

theorem exact (cache : Cache) (model : Option Nat) (p : Passage) (n : Nat)
    (h : lookup cache model p = some n) :
    ∃ e, cache p = some e ∧ e.passage = p ∧ e.model = model ∧ e.payload = n := by
  unfold lookup at h
  cases found : cache p with
  | none => simp [found] at h
  | some e =>
    simp only [found, Option.bind_some] at h
    split at h
    · rename_i same
      exact ⟨e, rfl, same.1, same.2, Option.some.inj h⟩
    · contradiction

def forget (cache : Cache) (key : Nat) : Cache :=
  fun p => if p.key = key then none else cache p

theorem erased (cache : Cache) (model : Option Nat) (p : Passage) :
    lookup (forget cache p.key) model p = none := by
  simp [lookup, forget]

theorem independent (cache : Cache) (model : Option Nat) (p : Passage)
    (key : Nat) (other : p.key ≠ key) :
    lookup (forget cache key) model p = lookup cache model p := by
  simp [lookup, forget, other]

-- Reopening drops the previous population. Failed openings give no entries.
def refresh (inputs : List Passage) (work : Cache) (success : Bool) : Cache :=
  fun p => if success ∧ p ∈ inputs then work p else none

theorem replaced (inputs : List Passage) (work : Cache) (ok : Bool)
    (p : Passage) (missing : ok = false ∨ p ∉ inputs) :
    refresh inputs work ok p = none := by
  rcases missing with h | h <;> simp [refresh, h]

def visible (allow : Nat → Bool) (choose : Passage → Bool) (rows : List Passage) :=
  rows.filter (fun p => allow p.key && choose p)

-- Only these rows can contribute to term counts, vector work, pending
-- counts and ordering. Even an arbitrary stale cache gets no extra vote.
def inputs (cache : Cache) (model : Option Nat) (allow : Nat → Bool)
    (choose : Passage → Bool) (rows : List Passage) :=
  (visible allow choose rows).map fun p => (p, lookup cache model p)

theorem hidden (cache : Cache) (model : Option Nat) (allow : Nat → Bool)
    (choose : Passage → Bool) (a b : List Passage) (x : Passage)
    (h : allow x.key = false ∨ choose x = false) :
    inputs cache model allow choose (a ++ x :: b) =
      inputs cache model allow choose (a ++ b) := by
  rcases h with h | h <;> simp [inputs, visible, h]

theorem sameView (a b : Cache) (model : Option Nat) (allow : Nat → Bool)
    (choose : Passage → Bool) (rows : List Passage)
    (same : ∀ p ∈ visible allow choose rows, a p = b p) :
    inputs a model allow choose rows = inputs b model allow choose rows := by
  apply List.map_congr_left
  intro p hp
  simp [lookup, same p hp]

-- Durable features are keyed by a model, field and passage text.
-- A digest equality stands for equality of these bytes. A hit is always
-- rebound to an already disclosed live source, even after renumbering.
structure Input where
  model : Nat
  kind : String
  field : String
  text : String
  deriving DecidableEq

abbrev Disk := Input → Option Nat

def rebind (disk : Disk) (model : Nat) (kind : String) (rows : List Passage)
    (chunk : Passage → String) : Cache :=
  fun p => if p ∈ rows then
    (disk ⟨model, kind, p.field, chunk p⟩).map fun n => ⟨p, some model, n⟩
  else none

theorem restored (disk : Disk) (model : Nat) (kind : String)
    (rows : List Passage) (chunk : Passage → String) (p : Passage) (n : Nat) :
    lookup (rebind disk model kind rows chunk) (some model) p = some n ↔
    p ∈ rows ∧ disk ⟨model, kind, p.field, chunk p⟩ = some n := by
  by_cases h : p ∈ rows
  · cases e : disk ⟨model, kind, p.field, chunk p⟩ <;> simp [lookup, rebind, h, e]
  · simp [lookup, rebind, h]

theorem noResurrection (disk : Disk) (model : Nat) (kind : String)
    (choose : Passage → Bool) (allow : Nat → Bool) (rows : List Passage)
    (chunk : Passage → String) (p : Passage) (revoked : allow p.key = false) :
    lookup (rebind disk model kind (visible allow choose rows) chunk) (some model) p = none := by
  simp [lookup, rebind, visible, revoked]

-- The model can affect ranking only when the reader can invoke it.
def usable (held : Bool) (limits : List Bool) (selected : Bool) :=
  held && limits.all id && selected

theorem narrowed (held selected : Bool) (limits : List Bool)
    (ok : usable held limits selected = true) :
    held = true ∧ (∀ v ∈ limits, v = true) ∧ selected = true := by
  simpa [usable, List.all_eq_true, and_assoc] using ok

-- Placement in a history segment. 'stop' includes the entire zero
-- terminator. A future append may reclaim the tail without consulting it.
def place (size stop len : Nat) : Option Nat :=
  if len ≤ 8388608 ∧ stop + 4096 + (len + 56) ≤ size then
    some (size - (len + 56))
  else none

theorem disjoint (size stop len start : Nat) (ok : place size stop len = some start) :
    stop + 4096 ≤ start ∧ start + (len + 56) = size ∧ len ≤ 8388608 := by
  unfold place at ok
  split at ok
  · simp only [Option.some.injEq] at ok
    omega
  · contradiction

theorem reclaimed (size stop len : Nat) (h : size < stop + 4096 + (len + 56)) :
    place size stop len = none := by
  simp [place, Nat.not_le.mpr h]

end Index
end Recall
