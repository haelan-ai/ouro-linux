-- SPDX-License-Identifier: MPL-2.0

import Foundation.Adequacy

namespace Purpose.Soil.Cases

-- The controller knows the two possible weather patterns. Equal
-- alternatives give the case of a known pattern.
def possible (u v : Weather) (a : Access) (sensor : Sensor) (want : Requirement) :=
  decide (∃ x y z : Bool, meets a want u (x,y) = true ∧ meets a want v (x,z) = true ∧
    (sensor.read (dusk u x) = sensor.read (dusk v x) → y = z))

theorem policy (u v : Weather) (a : Access) (sensor : Sensor) (want : Requirement) :
    possible u v a sensor want = true ↔ Feasible (pair u v) a sensor.read want := by
  rw [two, possible, decide_eq_true_eq]

-- Check a retrospective verdict over all deliveries, independent of
-- what a particular controller can issue or set out to achieve.
def observablePair (u v : Weather) (a b : Sensor) :=
  decide (∀ x y : Bool, report a b (u,x,y) = report a b (v,x,y) →
    goal u (x,y) = goal v (x,y))

theorem observation (u v : Weather) (a b : Sensor) :
    observablePair u v a b = true ↔
    Can (fun r : Bool × Plan => report a b (pair u v r.1, r.2))
      (fun r answer => answer = goal (pair u v r.1) r.2) := by
  rw [exactAnswer, observablePair, decide_eq_true_eq]
  constructor
  · rintro h ⟨i,p⟩ ⟨j,q⟩ eq
    have same : p = q := congrArg Prod.fst eq
    subst q
    cases i <;> cases j
    · rfl
    · exact h p.1 p.2 eq
    · exact (h p.1 p.2 eq.symm).symm
    · rfl
  · exact fun h x y => h (false, x, y) (true, x, y)

-- Keep the weather pair fixed for each test. The verdicts range over
-- all deliveries for rule and observer, and accessible ones for control.
def tests (u v : Weather) (a : Access) (first second : Sensor) :=
  (bounds u && bounds v, observablePair u v first second, possible u v a first goal)

theorem independent :
    let calm : Weather := ⟨-1, 0⟩
    let late : Access := ⟨1, false, true⟩
    tests mild rain late .level .level = (false, true, true) ∧
    tests mild calm late .hidden .hidden = (true, false, true) ∧
    tests mild calm ⟨0, true, true⟩ .status .status = (true, true, false) := by
  decide

def hindsight (w : Weather) (a : Access) :=
  decide (∃ x y : Bool, meets a goal w (x,y) = true)

def results (w : Weather) : String :=
  String.join ([(false,false), (false,true), (true,false), (true,true)].map
    fun p => if goal w p then "1" else "0")

def patterns : List Weather :=
  let changes : List Int := [-2, -1, 0, 1]
  changes.flatMap fun x => changes.map fun y => ⟨x,y⟩

def sensors : List (String × Sensor) :=
  [("hidden", .hidden), ("low", .low), ("status", .status), ("level", .level)]

def rows (i j : Nat) (u v : Weather) : IO Unit := do
  let adequate := bounds u && bounds v
  let necessary := !(goal u (false,false) || goal v (false,false))
  let scores := s!"{results u}\t{results v}\t{adequate}\t{necessary}"
  for grants in [:4] do
    for supply in [:3] do
      let access : Access := ⟨supply, grants.testBit 0, grants.testBit 1⟩
      let separate := hindsight u access && hindsight v access
      let fixed := possible u v access .hidden goal
      for (name, first) in sensors do
        let adaptive := possible u v access first goal
        let compliant := possible u v access first both
        let choices := s!"{separate}\t{fixed}\t{adaptive}\t{compliant}"
        for (other, second) in sensors do
          let inputs := s!"{i}\t{j}\t{grants}\t{supply}\t{name}\t{other}"
          IO.println s!"{inputs}\t{scores}\t{observablePair u v first second}\t{choices}"

end Purpose.Soil.Cases

open Purpose.Soil.Cases

def main : IO Unit := do
  IO.println ("u\tv\tgrants\tsupply\tfirst\tsecond\tleft\tright\tadequate\tnecessary\t" ++
    "observable\thindsight\tfixed\tadaptive\tcompliant")
  for (u, i) in patterns.zipIdx do
    for (v, j) in patterns.zipIdx do
      if i ≤ j then rows i j u v
