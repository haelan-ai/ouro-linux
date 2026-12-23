-- SPDX-License-Identifier: MPL-2.0

/-! Recovery of a declared collection. A clock that survived removal is
evidence even though the table can no longer return a value. The host
supplies the authenticated snapshot and holds the table exclusively. -/
namespace Recovery

inductive Cell where
  | untouched
  | live (value : Nat)
  | recovered (value : Nat)
  | retired
  deriving DecidableEq

abbrev Table := Nat → Cell

structure Row where
  key : Nat
  value : Nat
  allowed : Bool

-- The host establishes trust and current claims. Compatibility includes
-- the comparison of meanings and preservation of every old mask.
structure Evidence where
  trusted : Bool
  writer : Bool
  persistent : Bool
  compatible : Bool

def ready (e : Evidence) := e.trusted && e.writer && e.persistent && e.compatible

def unique (rows : List Row) : Bool := decide (rows.map Row.key).Nodup

def eligible (t : Table) (r : Row) :=
  decide (t r.key ≠ .untouched) || r.allowed

def approved (e : Evidence) (t : Table) (rows : List Row) :=
  ready e && unique rows && rows.all (eligible t)

def merge (t : Table) (rows : List Row) (k : Nat) : Cell :=
  match t k with
  | .untouched =>
    match rows.find? (fun r => r.key == k) with
    | none => .untouched
    | some row => .recovered row.value
  | value => value

def restore (e : Evidence) (t : Table) (rows : List Row) : Table :=
  if approved e t rows then merge t rows else t

theorem missingEvidence (e : Evidence) (t : Table) (rs : List Row)
    (h : ready e = false) : restore e t rs = t := by
  simp [restore, approved, h]

theorem duplicate (e : Evidence) (t : Table) (rs : List Row)
    (h : ¬(rs.map Row.key).Nodup) : restore e t rs = t := by
  simp [restore, approved, unique, h]

-- A single inadmissible candidate anywhere in the batch rules out
-- every write, including those which precede it in the input.
theorem noPrefix (e : Evidence) (t : Table) (rs : List Row) (r : Row)
    (member : r ∈ rs) (fresh : t r.key = .untouched) (denied : r.allowed = false) :
    restore e t rs = t := by
  unfold restore
  split
  · rename_i h
    have all := (Bool.and_eq_true_iff.mp h).2
    have one := List.all_eq_true.mp all r member
    simp [eligible, fresh, denied] at one
  · rfl

theorem currentWins (e : Evidence) (t : Table) (rs : List Row) (k : Nat)
    (used : t k ≠ .untouched) : restore e t rs k = t k := by
  unfold restore
  split
  · cases h : t k <;> simp_all [merge]
  · rfl

theorem deletionWins (e : Evidence) (t : Table) (rs : List Row) (k : Nat)
    (h : t k = .retired) : restore e t rs k = .retired := by
  rw [currentWins e t rs k (by simp [h]), h]

theorem repeatMerge (t : Table) (rs : List Row) : merge (merge t rs) rs = merge t rs := by
  funext k
  cases h : t k with
  | untouched =>
    cases m : rs.find? (fun r => r.key == k) <;> simp [merge, h, m]
  | _ => simp [merge, h]

theorem replay (e : Evidence) (t : Table) (rs : List Row) :
    restore e (restore e t rs) rs = restore e t rs := by
  by_cases h : approved e t rs = true
  · rw [show restore e t rs = merge t rs by simp [restore, h]]
    unfold restore
    split
    · exact repeatMerge t rs
    · rfl
  · simp [restore, h]

-- A chart needs a value measured during this run. Reading a file is
-- never sufficient evidence for a new point, even at a new address.
def sample : Cell → Option Nat
  | .live n => some n
  | _ => none

theorem noNewSample (e : Evidence) (t : Table) (rs : List Row) (k : Nat) :
    sample (restore e t rs k) = sample (t k) := by
  unfold restore
  split
  · cases h : t k with
    | untouched =>
      cases m : rs.find? (fun r => r.key == k) <;> simp [merge, sample, h, m]
    | _ => simp [merge, h]
  · rfl

-- Check the positive case as well. Rejecting every request would also
-- satisfy the preservation results above.
theorem installs (e : Evidence) (t : Table) (rs : List Row) (k : Nat) (r : Row)
    (h : approved e t rs = true) (unused : t k = .untouched)
    (found : rs.find? (fun x => x.key == k) = some r) :
    restore e t rs k = .recovered r.value := by
  simp [restore, h, merge, unused, found]

-- Grants come from the live system. A saved row has no grant field.
structure System where
  table : Table
  mayRead : Nat → Bool
  masked : Nat → Bool

def restart (e : Evidence) (s : System) (rs : List Row) : System :=
  { s with table := restore e s.table rs }

def observe (s : System) (k : Nat) : Option Nat :=
  if s.mayRead k && !s.masked k then
    match s.table k with
    | .live value | .recovered value => some value
    | _ => none
  else none

theorem preservesGrants (e : Evidence) (s : System) (rs : List Row) :
    (restart e s rs).mayRead = s.mayRead := rfl

theorem hidden (e : Evidence) (s : System) (a b : List Row) (k : Nat)
    (h : s.mayRead k = false ∨ s.masked k = true) :
    observe (restart e s a) k = observe (restart e s b) k := by
  cases h <;> simp_all [observe, restart]

inductive Retention where
  | undeclared | keep | forget
  deriving DecidableEq

def retention (persistent withdrawn : Bool) :=
  if persistent then (if withdrawn then Retention.forget else .keep) else .undeclared

theorem withdrawnNeverSaved (p : Bool) : retention p true ≠ .keep := by
  cases p <;> decide

end Recovery
