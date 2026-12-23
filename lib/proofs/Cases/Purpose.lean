-- SPDX-License-Identifier: MPL-2.0

import Foundation.Purpose
open Purpose Purpose.Side Purpose.Water

-- A dose might reach neither tray, the left tray or the right tray.
-- Zero represents a missing prediction, one a known failure to deliver.
private def effects (mask : Nat) : List (Option Side) :=
  let outcomes : List (Option Side) := [none, some left, some right]
  outcomes.zipIdx.filterMap fun (y, i) => if mask.testBit i then some y else none

private def bits (test : Side → Bool) : Nat :=
  (if test left then 1 else 0) + (if test right then 2 else 0)

private def name : Option Side → String
  | none => "hold"
  | some left => "left"
  | some right => "right"

def main : IO Unit := do
  IO.println "dry\taim\tleft\tright\tgrants\tpermitted\tpossible\tassured\tusable\tchoice\tenabling"
  let aims : List Aim := [.dry, .only left, .only right, .either]
  for grants in [:4] do
    for dry in [left, right] do
      for (aim, index) in aims.zipIdx do
        for l in [:8] do
          for r in [:8] do
            let t : Task := {
              dry, aim
              outcomes := fun side => effects (if side = left then l else r)
              allowed := fun side => grants.testBit (if side = left then 0 else 1)
            }
            let possible := bits fun a => (t.outcomes a).any (wants t)
            let inputs := s!"{name (some dry)}\t{index}\t{l}\t{r}\t{grants}"
            let answers := s!"{bits t.allowed}\t{possible}\t{bits (assured t)}\t{bits (usable t)}"
            let choice := pick (options t)
            let enabling := bits fun a =>
              choice.isNone && (pick (options (extend t (fun b => decide (b = a))))).isSome
            IO.println s!"{inputs}\t{answers}\t{name choice}\t{enabling}"
