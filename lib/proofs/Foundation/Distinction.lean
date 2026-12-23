-- SPDX-License-Identifier: MPL-2.0

import Foundation.Discovery

/- Which new observations could repair an inadequate description?
   Test names identify distinct attempts. The outcomes here have already
   passed the checks for conflicting reports about the same attempt. -/
namespace Purpose.Distinction

open Discovery Prediction

variable {Test Field Value : Type} [DecidableEq Value]
variable (read : Test → Field → Value) (h : History Test Bool)

def Gap (base : List Field) (a b : Test × Bool) :=
  a ∈ h ∧ b ∈ h ∧ key read base a.1 = key read base b.1 ∧ a.2 ≠ b.2

/-- This is evidence against a stable deterministic description. It
    does not tell us whether the readings or the stability premise hold. -/
theorem inadequate (base : List Field) :
    (∃ a b, Gap read h base a b) ↔ ¬∃ rule, Fits read h base rule := by
  rw [← representable, Bool.not_eq_true, conflict]
  simp only [Gap, ← exists_and_left]

omit [DecidableEq Value] in
/-- Any calculation using just the old fields, including an arbitrarily
    large collection of derived fields, must preserve this collision. -/
theorem noCalculation {base : List Field} {a b : Test × Bool}
    (witness : Gap read h base a b) {Data : Type}
    (derive : List Value → Data) (rule : Data → Bool) :
    ¬∀ e ∈ h, rule (derive (key read base e.1)) = e.2 := by
  intro correct
  obtain ⟨ha,hb,same,different⟩ := witness
  apply different
  rw [← correct a ha, ← correct b hb, same]

/-- Separating every pair on the list of gaps is both necessary and
    sufficient to fit this history with the extended vocabulary. -/
theorem separates (base extra : List Field) :
    (∃ rule, Fits read h (base ++ extra) rule) ↔
    ∀ a b, Gap read h base a b → key read extra a.1 ≠ key read extra b.1 := by
  rw [← representable, pairs]
  constructor
  · rintro fit a b ⟨ha,hb,same,different⟩ equal
    apply different
    apply fit a ha b hb
    simp only [key, List.map_append]
    unfold key at same equal
    rw [same, equal]
  · intro separate a ha b hb same
    have all := List.map_eq_map_iff.mp same
    have left : key read base a.1 = key read base b.1 :=
      List.map_congr_left fun f hf => all f (List.mem_append_left _ hf)
    have right : key read extra a.1 = key read extra b.1 :=
      List.map_congr_left fun f hf => all f (List.mem_append_right _ hf)
    exact Classical.byContradiction fun ne => separate a b ⟨ha,hb,left,ne⟩ right

/-- Copying the outcome into a field always works retrospectively when
    each attempt has one outcome. A perfect fit cannot certify timing. -/
theorem leakage (answer : Test → Bool) (agrees : ∀ e ∈ h, answer e.1 = e.2) :
    consistent (fun x (_ : Unit) => answer x) h [()] = true := by
  apply (pairs ..).mpr
  intro a ha b hb same
  rw [← agrees a ha, ← agrees b hb]
  simpa [key] using same

/-- A prediction transfers exactly when a past observation agrees on
    every selected field. A difference from one example never means
    the unseen case must have the opposite outcome. -/
theorem reuse {fs : List Field} (ok : consistent read h fs = true) (x : Test) (b : Bool) :
    forecast read h fs x = some b ↔ ∃ e ∈ h, key read fs e.1 = key read fs x ∧ e.2 = b := by
  rw [forced read ok]
  constructor
  · intro all
    by_cases seen : ∃ e ∈ h, key read fs e.1 = key read fs x
    · obtain ⟨e,he,same⟩ := seen
      obtain ⟨f,fit⟩ := (representable ..).mp ok
      exact ⟨e,he,same, by rw [← fit e he, same, all f fit]⟩
    · have answer := (forced read ok x b).mpr all
      rw [unseen read seen] at answer
      contradiction
  · rintro ⟨e,he,same,outcome⟩ rule fit
    rw [← same, fit e he, outcome]

/-- Adding a conclusive verdict refutes the grouping exactly when
    it contradicts a definite prior forecast. An unseen combination
    admits either verdict. -/
theorem refuted {fs : List Field} (ok : consistent read h fs = true) (x : Test) (b : Bool) :
    consistent read (h ++ [(x,b)]) fs = false ↔ forecast read h fs x = some (!b) := by
  rw [← Bool.not_eq_true, representable, forced read ok]
  constructor
  · intro impossible rule fit
    have different : rule (key read fs x) ≠ b := by
      intro equal
      apply impossible
      refine ⟨rule, ?_⟩
      intro e he
      rcases List.mem_append.mp he with old | last
      · exact fit e old
      · obtain rfl := List.mem_singleton.mp last
        exact equal
    cases b <;> simp_all
  · rintro answer ⟨rule, fit⟩
    have earlier : Fits read h fs rule := fun e he => fit e (List.mem_append_left _ he)
    have last : rule (key read fs x) = b := fit (x,b) (by simp)
    have contra := last.symm.trans (answer rule earlier)
    simp at contra

/-- If a disclosed subset already excludes every past attempt,
    asking for more comparisons cannot supply a matching attempt. -/
theorem stop {visible fs : List Field} (subset : ∀ f ∈ visible, f ∈ fs)
    (x : Test) (new : ∀ e ∈ h, key read visible e.1 ≠ key read visible x) :
    forecast read h fs x = none := by
  apply unseen
  rintro ⟨e,he,same⟩
  exact new e he (List.map_congr_left fun f hf =>
    List.map_eq_map_iff.mp same f (subset f hf))

-- A possible completion of the fourth attempt. Preserve every
-- comparison already available to the reader.
def Matches (fs : List Field) (v : Field → Value) :=
  ∃ e ∈ h, ∀ f ∈ fs, read e.1 f = v f

omit [DecidableEq Value] in
/-- When a previous attempt still matches and an unmeasured field
    can take a fresh value, the available comparisons leave open
    whether any previous attempt will match the complete key. -/
theorem needComparison [DecidableEq Field] {known fs : List Field}
    {j : Field} (required : j ∈ fs) (unknown : j ∉ known)
    (x : Field → Value) (possible : Matches read h known x)
    (fresh : Value) (new : ∀ e ∈ h, read e.1 j ≠ fresh) :
    ∃ y z, (∀ f ∈ known, y f = x f ∧ z f = x f) ∧
      (∀ f, f ≠ j → y f = z f) ∧ Matches read h fs y ∧ ¬Matches read h fs z := by
  obtain ⟨a,ha,like⟩ := possible
  refine ⟨read a.1, fun f => if f = j then fresh else read a.1 f, ?_, ?_, ?_, ?_⟩
  · intro f hf
    have other : f ≠ j := fun eq => unknown (eq ▸ hf)
    simp [other, like f hf]
  · intro f other
    simp [other]
  · exact ⟨a,ha,fun _ _ => rfl⟩
  · rintro ⟨b,hb,eq⟩
    exact new b hb (by simpa using eq j required)

-- Private values can be replaced by any local names preserving
-- equality on the disclosed attempts. No global identifiers are needed.
variable {Other : Type} [DecidableEq Other] (alt : Test → Field → Other)

def SameOn (fs : List Field) (x y : Test) :=
  ∀ f ∈ fs, read x f = read y f ↔ alt x f = alt y f

omit [DecidableEq Value] [DecidableEq Other] in
theorem keys {fs : List Field} {x y : Test} (same : SameOn read alt fs x y) :
    key read fs x = key read fs y ↔ key alt fs x = key alt fs y := by
  simp only [key, List.map_eq_map_iff]
  exact forall_congr' fun f => forall_congr' fun hf => same f hf

theorem sameFit {fs : List Field} (same : ∀ a ∈ h, ∀ b ∈ h, SameOn read alt fs a.1 b.1) :
    consistent read h fs = true ↔ consistent alt h fs = true := by
  rw [pairs, pairs]
  exact forall_congr' fun a => forall_congr' fun ha =>
    forall_congr' fun b => forall_congr' fun hb => by rw [keys read alt (same a ha b hb)]

theorem samePrediction {fs : List Field} (ok : consistent read h fs = true)
    (past : ∀ a ∈ h, ∀ b ∈ h, SameOn read alt fs a.1 b.1)
    (x : Test) (now : ∀ e ∈ h, SameOn read alt fs e.1 x) (b : Bool) :
    forecast read h fs x = some b ↔ forecast alt h fs x = some b := by
  rw [reuse read h ok, reuse alt h ((sameFit read h alt past).mp ok)]
  exact exists_congr fun e => and_congr_right fun he => by rw [keys read alt (now e he)]

end Purpose.Distinction
