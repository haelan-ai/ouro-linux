-- SPDX-License-Identifier: MPL-2.0

import Ring.Inventory

open Inventory

/-- Vary the gardener's grant and the assistant's scope separately.
    Changes replace a source even if they preserve its rights. -/
def main : IO Unit := do
  IO.println "case\twaiting\tfresh"
  for i in List.range 64 do
    let changed := fun k => i.testBit (k + 2)
    let current := fun k => some (if changed k then 2 else 1)
    let allows := fun k => if changed k then i.testBit (k + 4) else i.testBit k
    let pins : List Pin := [⟨0, 1⟩, ⟨1, 1⟩]
    let next := pins.map fun p => { p with serial := (current p.key).getD 0 }
    let waiting := reserve current pins (i.testBit 0) (i.testBit 1)
    let fresh := reserve current next (allows 0) (allows 1)
    IO.println s!"{i}\t{waiting}\t{fresh}"
