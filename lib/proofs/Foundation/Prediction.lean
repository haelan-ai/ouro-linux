-- SPDX-License-Identifier: MPL-2.0

import Foundation.Experiment
import Foundation.Evidence

/- A model states which replies a test could give. It may allow more
   than one. A history contains the usable, undisputed observations of
   this subject under these conditions. -/
namespace Purpose.Prediction

/-- For one run, freeze the accepted statements at the start of the test.
    The harness supplies the boundary. A field identifies a test within
    this run. Each statement identifies its exact Engine and revision. -/
structure Trial where
  before : List Evidence.Statement
  after : List Evidence.Statement

def Eligible (v : Evidence.View) (run : Trial) (p r : Evidence.Statement) :=
  p ∈ run.before ∧ r ∈ run.after ∧ p.field = r.field ∧
  p.form = .hypothesis ∧ r.form = .observation ∧
  Evidence.current v p = true ∧ Evidence.current v r = true

theorem noBackfill {run : Trial} {p : Evidence.Statement} (late : p ∉ run.before)
    (more : List Evidence.Statement) (v : Evidence.View) (r : Evidence.Statement) :
    ¬Eligible v {run with after := run.after ++ more} p r :=
  fun ok => late ok.1

theorem exactPair {v : Evidence.View} {run : Trial} {p r : Evidence.Statement}
    (ok : Eligible v run p r) :
    p.engine = r.engine ∧ p.revision = v.revision p.address ∧
    r.revision = v.revision r.address := by
  obtain ⟨_, _, _, _, _, hp, hr⟩ := ok
  simp [Evidence.current, and_assoc] at hp hr
  exact ⟨hp.1.trans hr.1.symm, hp.2.1, hr.2.1⟩

theorem timeCannotCreateCredit {v : Evidence.View} {run : Trial}
    {p r : Evidence.Statement} {t : Nat} (advance : v.now ≤ t)
    (later : Eligible {v with now := t} run p r) : Eligible v run p r := by
  obtain ⟨a,b,c,d,e,f,g⟩ := later
  exact ⟨a,b,c,d,e,Evidence.earlier advance f,Evidence.earlier advance g⟩

variable {Model Test Reply : Type}

abbrev History (Test Reply : Type) := List (Test × Reply)

variable (predict : Model → Test → Reply → Bool)

/-- Check the original forecasts against all the retained observations. -/
def fits (m : Model) (history : History Test Reply) :=
  history.all fun entry => predict m entry.1 entry.2

def remaining (models : List Model) (history : History Test Reply) :=
  models.filter fun m => fits predict m history

theorem retained (models : List Model) (history : History Test Reply) (m : Model) :
    m ∈ remaining predict models history ↔
      m ∈ models ∧ ∀ e ∈ history, predict m e.1 e.2 = true := by
  simp [remaining, fits]

/-- A rejection needs a witness. A match with some other explanation
    cannot be that witness. -/
theorem falsified {models : List Model} {m : Model} (start : m ∈ models)
    (history : History Test Reply) :
    m ∉ remaining predict models history ↔
      ∃ e ∈ history, predict m e.1 e.2 = false := by
  simp [retained, start]

/-- An explanation which permits every reply can survive forever.
    Survival alone gives no reason to prefer it. -/
theorem unfalsifiable {models : List Model} {m : Model} (start : m ∈ models) :
    (∀ h, m ∈ remaining predict models h) ↔ ∀ t r, predict m t r = true := by
  constructor
  · intro all t r
    exact ((retained ..).mp (all [(t,r)])).2 (t,r) (by simp)
  · intro any h
    exact (retained ..).mpr ⟨start, fun e _ => any e.1 e.2⟩

/-- Filtering in stages and replaying the combined evidence agree
    while the predictions stay fixed. -/
theorem replay (models : List Model) (xs ys : History Test Reply) :
    remaining predict models (xs ++ ys) =
      remaining predict (remaining predict models xs) ys := by
  simp [remaining, fits, List.filter_filter, Bool.and_comm]

/-- An observation can force reconsideration even when all the
    survivors agree. Exclude the already empty starting state. -/
def RefutesAll (live : List Model) (t : Test) (r : Reply) :=
  live ≠ [] ∧ ∀ m ∈ live, predict m t r = false

theorem challenge (models : List Model) (h : History Test Reply) (t : Test) (r : Reply) :
    RefutesAll predict (remaining predict models h) t r ↔
      remaining predict models h ≠ [] ∧ remaining predict models (h ++ [(t,r)]) = [] := by
  rw [replay]
  simp [RefutesAll, List.eq_nil_iff_forall_not_mem, retained]

/-- Withdrawing evidence can reopen a possibility. Reordering or
    repeating the same observations cannot change the survivors. -/
theorem withdrawal (models : List Model) {xs ys : History Test Reply}
    (less : ∀ e ∈ ys, e ∈ xs) :
    ∀ m ∈ remaining predict models xs, m ∈ remaining predict models ys := by
  intro m h
  obtain ⟨initial, fit⟩ := (retained ..).mp h
  exact (retained ..).mpr ⟨initial, fun e hy => fit e (less e hy)⟩

/-- A conclusion must have a witness and hold under every survivor. -/
def Justified (models : List Model) (history : History Test Reply) (claim : Model → Prop) :=
  let live := remaining predict models history
  live ≠ [] ∧ ∀ m ∈ live, claim m

theorem exhausted {models : List Model} {history : History Test Reply}
    (empty : remaining predict models history = []) (claim : Model → Prop) :
    ¬Justified predict models history claim := by
  simp [Justified, empty]

/-- This is a conditional guarantee. Both coverage of the true model
    and fidelity of the retained readings are premises. -/
theorem sound {models : List Model} {history : History Test Reply} {actual : Model}
    {claim : Model → Prop} (covered : actual ∈ models)
    (faithful : ∀ e ∈ history, predict actual e.1 e.2 = true)
    (conclusion : Justified predict models history claim) : claim actual :=
  conclusion.2 actual ((retained ..).mpr ⟨covered, faithful⟩)

/-- Indistinguishability on an entire test menu is equivalent to surviving
    the same histories on that menu. A singleton history proves necessity. -/
theorem indistinguishable (allowed : Test → Prop) (x y : Model) :
    (∀ t, allowed t → ∀ r, predict x t r = predict y t r) ↔
    ∀ h : History Test Reply, (∀ e ∈ h, allowed e.1) → fits predict x h = fits predict y h := by
  constructor
  · intro same h available
    apply Bool.eq_iff_iff.mpr
    simp only [fits, List.all_eq_true]
    exact forall_congr' fun e => forall_congr' fun he => by rw [same e.1 (available e he)]
  · intro histories t ok r
    simpa [fits] using histories [(t,r)] (by simp [ok])

/-- Even an adaptive plan cannot identify a hidden difference when
    every safe, authorized test in common has the same possible replies. -/
theorem noDiagnosis (p : Experiment.Protocol Model Test Reply) (x y : Model)
    (same : ∀ t, Experiment.Ready p x t → Experiment.Ready p y t →
      ∀ r, p.responds x t r ↔ p.responds y t r)
    (cause : Model → Bool) (different : cause x ≠ cause y) :
    ¬∃ plan, Experiment.Wins p (fun m b => cause m = b) x plan ∧
      Experiment.Wins p (fun m b => cause m = b) y plan := by
  rintro ⟨plan, left, right⟩
  obtain ⟨t, hx, hy, separate⟩ := Experiment.required p _ (x := x) (y := y)
    (fun _ a b => different (a.trans b.symm)) plan left right
  obtain ⟨r, h⟩ := hx.2.2
  exact separate ⟨r, h, (same t hx hy r).mp h⟩

/-- Without restricting the model class, any deterministic explanation
    that fits the past has a rival predicting the opposite on a new test. -/
theorem hindsight (history : History Test Bool) (next : Test)
    (unseen : ∀ e ∈ history, e.1 ≠ next)
    (model : Test → Bool) (matchesPast : ∀ e ∈ history, model e.1 = e.2) :
    ∃ rival : Test → Bool, (∀ e ∈ history, rival e.1 = e.2) ∧ rival next ≠ model next := by
  classical
  refine ⟨fun t => if t = next then !(model t) else model t, ?_, ?_⟩
  · intro e h
    simp [unseen e h, matchesPast e h]
  · simp

end Purpose.Prediction
