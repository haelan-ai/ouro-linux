-- SPDX-License-Identifier: MPL-2.0

import Ring.Enforcement
open Enforcement

-- The writer proposes level 2 in place of level 1. An independent
-- reader asks for the installed level after the decision.
def main : IO Unit := do
  IO.println "mask\taccepted\tvisible\tlevel"
  for mask in List.range 256 do
    let bit := mask.testBit
    let c : Call := ⟨1, 1, [2]⟩
    let s : State := {
      enrolled := if bit 0 then some 1 else none
      claim := some (1, if bit 1 then 1 else 2)
      route := if bit 2 then .ordinary else .managed
      granted := fun p => p == c.writer || bit 3
      schema := fun value => value == 1 || bit 4
      revision := 2
      value := 1
    }
    let r : Report := ⟨2, if bit 5 then 2 else 1, 0, 1⟩
    let accepted := decide (judge s c r = .accepted)
    let level := project (step s c r) (bit 6) (bit 7)
    IO.println s!"{mask}\t{accepted}\t{level.isSome}\t{level.getD 0}"
