-- SPDX-License-Identifier: MPL-2.0

/-!
Addresses in a permission-filtered catalog. A subject groups the
published facets of one kind. Only an exact type can be used as a
concrete target. The model starts after parsing and access checks.
-/
namespace Addresses

structure Subject where
  space : Nat
  kind : Nat
  deriving DecidableEq

structure Entry where
  subject : Subject
  version : Nat
  facet : Option Nat
  visible : Bool
  role : Nat
  deriving DecidableEq

structure Query where
  subject : Subject
  facet : Option Nat

def accepts (q : Query) (t : Entry) : Prop :=
  t.visible = true ∧ t.subject = q.subject ∧ (q.facet = none ∨ t.facet = q.facet)

instance (q : Query) (t : Entry) : Decidable (accepts q t) := by
  unfold accepts
  infer_instance

-- Zero denotes no matching entry. The successor encoding includes v0.
def latest (q : Query) : List Entry → Nat
  | [] => 0
  | t :: rest => max (if accepts q t then t.version + 1 else 0) (latest q rest)

theorem above (q : Query) (n : Nat) (xs : List Entry) :
    n < latest q xs ↔ ∃ t ∈ xs, accepts q t ∧ n ≤ t.version := by
  induction xs with
  | nil => simp [latest]
  | cons t ts ih =>
    have ltMax (a b : Nat) : n < max a b ↔ n < a ∨ n < b := by omega
    by_cases h : accepts q t <;>
      simp [latest, h, ltMax, ih, Nat.lt_succ_iff, or_and_right, exists_or]

theorem exactLatest (q : Query) (xs : List Entry) (v : Nat) :
    latest q xs = v + 1 ↔
      (∃ t ∈ xs, accepts q t ∧ t.version = v) ∧
      (∀ t ∈ xs, accepts q t → t.version ≤ v) := by
  constructor
  · intro eq
    have bound : ∀ t ∈ xs, accepts q t → t.version ≤ v := by
      intro t ht h
      have := (above q t.version xs).mpr ⟨t, ht, h, Nat.le_refl _⟩
      omega
    obtain ⟨t, ht, h, low⟩ := (above q v xs).mp (by omega)
    exact ⟨⟨t, ht, h, Nat.le_antisymm (bound t ht h) low⟩, bound⟩
  · rintro ⟨⟨t, ht, h, hv⟩, upper⟩
    have low := (above q v xs).mpr ⟨t, ht, h, by omega⟩
    have high : ¬ v + 1 < latest q xs := by
      intro bad
      obtain ⟨u, hu, a, b⟩ := (above q (v+1) xs).mp bad
      have := upper u hu a
      omega
    omega

def concrete (q : Query) (xs : List Entry) (t : Entry) : Prop :=
  t ∈ xs ∧ accepts q t ∧ t.facet = q.facet ∧ latest q xs = t.version + 1

theorem noInferredWrite {q : Query} {xs : List Entry} {t : Entry}
    (h : concrete q xs t) :
    t ∈ xs ∧ t.visible = true ∧ t.subject = q.subject ∧ t.facet = q.facet :=
  ⟨h.1, h.2.1.1, h.2.1.2.1, h.2.2.1⟩

-- A permutation, or any change confined to invisible publications,
-- preserves both the version and the set of concrete targets.
theorem sameView (q : Query) (xs ys : List Entry)
    (same : ∀ t, t.visible = true → (t ∈ xs ↔ t ∈ ys)) :
    latest q xs = latest q ys ∧ ∀ t, concrete q xs t ↔ concrete q ys t := by
  have identical (n : Nat) : n < latest q xs ↔ n < latest q ys := by
    rw [above, above]
    constructor
    · rintro ⟨t, h, a, b⟩
      exact ⟨t, (same t a.1).mp h, a, b⟩
    · rintro ⟨t, h, a, b⟩
      exact ⟨t, (same t a.1).mpr h, a, b⟩
  have eq : latest q xs = latest q ys := by
    have := identical (latest q xs)
    have := identical (latest q ys)
    omega
  refine ⟨eq, ?_⟩
  intro t
  by_cases h : t.visible = true
  · simp [concrete, eq, same t h]
  · simp [concrete, accepts, h]

def relabel (f : Nat → Nat) (t : Entry) : Entry := {t with facet := t.facet.map f}
def ask (f : Nat → Nat) (q : Query) : Query := {q with facet := q.facet.map f}

theorem transport (f : Nat → Nat) (one : ∀ x y, f x = f y → x = y)
    (q : Query) (xs : List Entry) :
    latest (ask f q) (xs.map (relabel f)) = latest q xs ∧
    ∀ t ∈ xs, (relabel f t).role = t.role ∧
      (concrete (ask f q) (xs.map (relabel f)) (relabel f t) ↔ concrete q xs t) := by
  have mapped (a b : Option Nat) : a.map f = b.map f ↔ a = b := by
    have inj (x y : Nat) : f x = f y ↔ x = y := ⟨one x y, fun h => congrArg f h⟩
    cases a <;> cases b <;> simp [inj]
  have matchesEntry (t : Entry) : accepts (ask f q) (relabel f t) ↔ accepts q t := by
    simp [accepts, ask, relabel, mapped]
  have eq : latest (ask f q) (xs.map (relabel f)) = latest q xs := by
    induction xs with
    | nil => rfl
    | cons t ts ih => simp [latest, matchesEntry, ih, show (relabel f t).version = t.version from rfl]
  refine ⟨eq, ?_⟩
  intro t ht
  have mem := List.mem_map_of_mem (f := relabel f) ht
  refine ⟨rfl, ?_⟩
  simp only [concrete, mem, ht, eq, matchesEntry, true_and]
  simp [relabel, ask, mapped]

-- Whether an ID can be omitted is local to the exact version printed.
def displayId (latestVersion singleton : Bool) (id : Nat) : Option Nat :=
  if latestVersion && singleton && id == 0 then none else some id

def readId (latestVersion singleton : Bool) (written : Option Nat) : Option Nat :=
  written.or (if latestVersion && singleton then some 0 else none)

theorem roundTrip (latestVersion singleton : Bool) (id : Nat) :
    readId latestVersion singleton (displayId latestVersion singleton id) = some id := by
  cases latestVersion <;> cases singleton <;> cases id <;> simp [readId, displayId, Option.or]

#print axioms above
#print axioms exactLatest
#print axioms noInferredWrite
#print axioms sameView
#print axioms transport
#print axioms roundTrip

end Addresses
