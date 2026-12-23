-- SPDX-License-Identifier: MPL-2.0

import Foundation.Prediction

/- Which distinctions are needed to explain different outcomes?
   The learner receives a vocabulary of fields and observations.
   It has no list of candidate rules or access to untried outcomes. -/
namespace Purpose.Discovery

open Prediction

variable {Test Field Value : Type} [DecidableEq Value]
variable (read : Test → Field → Value)

def key (fields : List Field) (x : Test) := fields.map (read x)

-- A deterministic rule can use only the selected fields.
def Fits (h : History Test Bool) (fields : List Field) (rule : List Value → Bool) :=
  ∀ e ∈ h, rule (key read fields e.1) = e.2

def consistent (h : History Test Bool) (fields : List Field) :=
  h.all fun a => h.all fun b =>
    decide (key read fields a.1 = key read fields b.1 → a.2 = b.2)

theorem pairs (h : History Test Bool) (fields : List Field) :
    consistent read h fields = true ↔ ∀ a ∈ h, ∀ b ∈ h,
      key read fields a.1 = key read fields b.1 → a.2 = b.2 := by
  simp [consistent]

-- The fallback is used only for keys absent from the history. Choosing
-- both fallbacks lets us test whether the history forces an answer.
def complete (h : History Test Bool) (fields : List Field) (fallback : Bool)
    (k : List Value) :=
  if h.any (fun e => decide (key read fields e.1 = k ∧ e.2 ≠ fallback))
  then !fallback else fallback

theorem completion {h : History Test Bool} {fields : List Field}
    (ok : consistent read h fields = true) (fallback : Bool) :
    Fits read h fields (complete read h fields fallback) := by
  intro e he
  unfold complete
  split
  next found =>
    obtain ⟨a, ha, equal, different⟩ := (show ∃ a ∈ h,
        key read fields a.1 = key read fields e.1 ∧ a.2 ≠ fallback from by simpa using found)
    rw [← (pairs ..).mp ok a ha e he equal]
    cases fallback <;> cases hv : a.2 <;> simp_all
  next absent =>
    apply Classical.byContradiction
    intro neq
    apply absent
    exact List.any_eq_true.mpr ⟨e, he, decide_eq_true ⟨rfl, Ne.symm neq⟩⟩

theorem representable (h : History Test Bool) (fields : List Field) :
    consistent read h fields = true ↔ ∃ rule, Fits read h fields rule := by
  constructor
  · exact fun ok => ⟨_, completion read ok false⟩
  · rintro ⟨rule, fit⟩
    apply (pairs ..).mpr
    intro a ha b hb equal
    rw [← fit a ha, ← fit b hb, equal]

def forecast (h : History Test Bool) (fields : List Field) (x : Test) : Option Bool :=
  let k := key read fields x
  let left := complete read h fields false k
  let right := complete read h fields true k
  if left = right then some left else none

theorem unseen {h : History Test Bool} {fields : List Field} {x : Test}
    (fresh : ¬∃ e ∈ h, key read fields e.1 = key read fields x) :
    forecast read h fields x = none := by
  have miss (v : Bool) : complete read h fields v (key read fields x) = v := by
    unfold complete
    split
    next found =>
      obtain ⟨e, he, hv⟩ := List.any_eq_true.mp found
      exact (fresh ⟨e, he, (of_decide_eq_true hv).1⟩).elim
    next => rfl
  simp [forecast, miss]

/-- A fresh identifier in the key prevents transfer to the next event,
    even if every other field matches a previous observation. -/
theorem freshIdentifier {h : History Test Bool} {fields : List Field} {x : Test}
    {f : Field} (included : f ∈ fields) (fresh : ∀ e ∈ h, read e.1 f ≠ read x f) :
    forecast read h fields x = none := by
  apply unseen
  rintro ⟨e, he, eq⟩
  exact fresh e he (List.map_eq_map_iff.mp eq f included)

theorem forced {h : History Test Bool} {fields : List Field}
    (ok : consistent read h fields = true) (x : Test) (b : Bool) :
    forecast read h fields x = some b ↔
      ∀ rule, Fits read h fields rule → rule (key read fields x) = b := by
  constructor
  · intro answer rule fit
    by_cases seen : ∃ e ∈ h, key read fields e.1 = key read fields x
    · obtain ⟨e, he, same⟩ := seen
      have l := completion read ok false e he
      have r := completion read ok true e he
      rw [same] at l r
      simp [forecast, l, r] at answer
      rw [← same, fit e he, answer]
    · rw [unseen read seen] at answer
      contradiction
  · intro all
    simp [forecast, all _ (completion read ok false), all _ (completion read ok true)]

/-- A genuine contradiction within the proposed grouping supplies
    a pair of records that any replacement has to distinguish. -/
theorem conflict (h : History Test Bool) (fields : List Field) :
    consistent read h fields = false ↔ ∃ a ∈ h, ∃ b ∈ h,
      key read fields a.1 = key read fields b.1 ∧ a.2 ≠ b.2 := by
  rw [← Bool.not_eq_true, pairs]
  simp only [Classical.not_forall, exists_prop, ne_eq]

theorem refineFields {h : History Test Bool} {xs ys : List Field}
    (more : ∀ f ∈ xs, f ∈ ys) (ok : consistent read h xs = true) :
    consistent read h ys = true := by
  apply (pairs ..).mpr
  intro a ha b hb same
  apply (pairs ..).mp ok a ha b hb
  exact List.map_congr_left fun f hf => List.map_eq_map_iff.mp same f (more f hf)

def subsets : List Field → List (List Field)
  | [] => [[]]
  | f :: fs =>
    let rest := subsets fs
    rest ++ rest.map (f :: ·)

theorem allChoices (xs menu : List Field) :
    xs ∈ subsets menu ↔ List.Sublist xs menu := by
  induction menu generalizing xs with
  | nil => simp [subsets]
  | cons f fs ih =>
    simp [subsets, List.sublist_cons_iff, ih, eq_comm, and_comm]

variable [DecidableEq Field]

def without (f : Field) (fields : List Field) := fields.filter (· != f)

def discover (h : History Test Bool) (menu : List Field) :=
  (subsets menu).filter fun fields => consistent read h fields &&
    fields.all fun f => !(consistent read h (without f fields))

/-- Every selected field has a witness to why it is needed in this
    candidate. Another candidate may use entirely different fields. -/
theorem generated (h : History Test Bool) (menu fields : List Field) :
    fields ∈ discover read h menu ↔ List.Sublist fields menu ∧
      (∃ rule, Fits read h fields rule) ∧ ∀ f ∈ fields,
        ∃ a ∈ h, ∃ b ∈ h, key read (without f fields) a.1 = key read (without f fields) b.1 ∧
          a.2 ≠ b.2 := by
  simp only [discover, List.mem_filter, Bool.and_eq_true, List.all_eq_true,
    Bool.not_eq_true', allChoices, ← representable, ← conflict]

theorem minimal {h : History Test Bool} {menu fields : List Field}
    (found : fields ∈ discover read h menu) {smaller : List Field}
    (subset : ∀ f ∈ smaller, f ∈ fields) (fit : consistent read h smaller = true) :
    ∀ f ∈ fields, f ∈ smaller := by
  intro f hf
  apply Classical.byContradiction
  intro missing
  have more : ∀ g ∈ smaller, g ∈ without f fields := by
    intro g hg
    have ne : g ≠ f := by rintro rfl; exact missing hg
    simp [without, subset g hg, ne]
  have bad := (conflict ..).mpr (((generated ..).mp found).2.2 f hf)
  exact Bool.false_ne_true (bad.symm.trans (refineFields read more fit))

/- Leave one combination of Boolean fields unobserved. A rule may
   ignore a field without knowing in advance which field it is. -/
namespace Boolean

abbrev Input (F : Type) := F → Bool

def toggle (x : Input Field) (i : Field) : Input Field :=
  fun j => if j = i then !(x j) else x j

def Ignores (rule : Input Field → Bool) (i : Field) :=
  ∀ x, rule (toggle x i) = rule x

theorem changed (x : Input Field) (i : Field) : toggle x i ≠ x := by
  intro eq
  have h := congrFun eq i
  simp [toggle] at h

/-- Two rules which each ignore a field and agree away from one
    corner also agree there. If the fields differ, use the other
    three corners of the square spanned by those two fields. -/
theorem square {a b : Input Field → Bool} {i j : Field}
    (left : Ignores a i) (right : Ignores b j) (x : Input Field)
    (others : ∀ y, y ≠ x → a y = b y) : a x = b x := by
  by_cases eq : i = j
  · subst j
    exact (left x).symm.trans ((others _ (changed x i)).trans (right x))
  have far : toggle (toggle x i) j ≠ x := by
    intro equal
    have h := congrFun equal i
    simp [toggle, eq] at h
  have commute : toggle (toggle x i) j = toggle (toggle x j) i := by
    funext k
    by_cases ki : k = i
    · subst k
      simp [toggle, eq]
    · simp [toggle, ki]
  calc
    a x = a (toggle x i) := (left x).symm
    _ = b (toggle x i) := others _ (changed x i)
    _ = b (toggle (toggle x i) j) := (right _).symm
    _ = a (toggle (toggle x i) j) := (others _ far).symm
    _ = a (toggle x j) := by rw [commute, left _]
    _ = b (toggle x j) := others _ (changed x j)
    _ = b x := right x

theorem outside {fs : List Field} {j : Field} (unused : j ∉ fs)
    (rule : List Bool → Bool) :
    Ignores (fun y : Input Field => rule (key id fs y)) j := by
  intro y
  apply congrArg rule
  apply List.map_congr_left
  intro k hk
  have ne : k ≠ j := fun eq => unused (eq ▸ hk)
  simp [toggle, ne]

/-- When the actual rule ignores some field and the vocabulary
    contains every field, every generated minimal explanation must
    give the right answer for the single missing combination. -/
theorem heldOut {actual : Input Field → Bool} {i : Field}
    (independent : Ignores actual i) {menu fs : List Field} (all : ∀ j, j ∈ menu)
    {h : History (Input Field) Bool} (faithful : ∀ e ∈ h, actual e.1 = e.2)
    (x : Input Field) (covered : ∀ y, y ≠ x → (y, actual y) ∈ h)
    (selected : fs ∈ discover id h menu) :
    forecast id h fs x = some (actual x) := by
  have smaller : consistent id h (without i menu) = true := by
    apply (pairs ..).mpr
    intro a ha b hb same
    rw [← faithful a ha, ← faithful b hb]
    have rest (k) (hk : k ≠ i) : a.1 k = b.1 k :=
      List.map_eq_map_iff.mp same k (by simp [without, all, hk])
    by_cases equal : a.1 i = b.1 i
    · have e : a.1 = b.1 := funext fun j => by
        by_cases hj : j = i
        · exact hj ▸ equal
        · exact rest j hj
      rw [e]
    · have e : toggle a.1 i = b.1 := by
        funext j
        by_cases hj : j = i
        · subst j
          simp [toggle]
          cases h₁ : a.1 i <;> cases h₂ : b.1 i <;> simp_all
        · simp [toggle, hj, rest j hj]
      exact (independent a.1).symm.trans (congrArg actual e)
  have missing : ∃ j, j ∉ fs := by
    apply Classical.byContradiction
    intro none
    have every (j : Field) : j ∈ fs := Classical.byContradiction fun bad => none ⟨j, bad⟩
    have incl := minimal id selected (fun j _ => every j) smaller
    simpa [without] using incl i (every i)
  obtain ⟨j, hj⟩ := missing
  have ok := (representable ..).mpr ((generated ..).mp selected).2.1
  apply (forced id ok x (actual x)).mpr
  intro rule fit
  exact square (outside hj rule) independent x (fun y hy => fit _ (covered y hy))

/-- With precisely one combination missing, a correct forecast using
    this learner is possible exactly when some field is irrelevant.
    Otherwise even a unique candidate can only abstain or be wrong. -/
theorem transfer {actual : Input Field → Bool} {menu fs : List Field}
    (all : ∀ j, j ∈ menu) {h : History (Input Field) Bool}
    (faithful : ∀ e ∈ h, actual e.1 = e.2) (x : Input Field)
    (covered : ∀ y, y ≠ x → (y, actual y) ∈ h) (missing : ∀ e ∈ h, e.1 ≠ x)
    (selected : fs ∈ discover id h menu) :
    forecast id h fs x = some (actual x) ↔ ∃ j, Ignores actual j := by
  constructor
  · intro answer
    obtain ⟨rule, fit⟩ := ((generated ..).mp selected).2.1
    have equal : actual = fun y => rule (key id fs y) := by
      funext y
      by_cases hy : y = x
      · subst y
        have ok := (representable id h fs).mpr ⟨rule, fit⟩
        exact ((forced id ok x _).mp answer rule fit).symm
      · exact (fit _ (covered y hy)).symm
    have absent : ∃ j, j ∉ fs := by
      apply Classical.byContradiction
      intro none
      have fresh : ¬∃ e ∈ h, key id fs e.1 = key id fs x := by
        rintro ⟨e, he, same⟩
        apply missing e he
        exact funext fun j => List.map_eq_map_iff.mp same j
          (Classical.byContradiction fun bad => none ⟨j, bad⟩)
      rw [unseen id fresh] at answer
      contradiction
    obtain ⟨j,hj⟩ := absent
    rw [equal]
    exact ⟨j, outside hj rule⟩
  · rintro ⟨j,hj⟩
    exact heldOut hj all faithful x covered selected

end Boolean

end Purpose.Discovery
