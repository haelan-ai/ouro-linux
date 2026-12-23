-- SPDX-License-Identifier: MPL-2.0

import Engine.Upgrade
open Upgrade

/-- Vary the transfer, the durable result and the later quote independently.
    Bits describing the final observation never affect the commit column. -/
def main : IO Unit := do
  IO.println "case\tstaged\tcommitted\tpinned"
  for i in List.range 4096 do
    let alt := fun (bit : Nat) => if i.testBit bit then 2 else 1
    let expected : Composition := ⟨1,1⟩
    let report : Selection := ⟨⟨alt 0,alt 1⟩,alt 2,1⟩
    let asked : Admission := ⟨⟨1,1⟩,⟨1,1⟩,report⟩
    let result : Admission := ⟨⟨1,alt 3⟩,⟨1,alt 4⟩,⟨⟨alt 5,alt 6⟩,alt 7,alt 8⟩⟩
    let t := if i.testBit 9 then Trial.rolledBack else Trial.committed
    let q : Option Quote := if i.testBit 10 then none else some ⟨⟨1,1⟩,alt 11⟩
    let staged := (stage expected 1 report).isSome
    let committed := staged && (finish asked result t).isSome
    let pinned := (authorize expected 1 asked result t q).isSome
    IO.println s!"{i}\t{staged}\t{committed}\t{pinned}"
