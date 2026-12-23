-- SPDX-License-Identifier: MPL-2.0

import Client.Query
open Query

private def name : Nat → String
  | 1 => "a"
  | 2 => "b"
  | 3 => "c"
  | _ => "-"

-- Another collection may contain a readable record with the same ID.
def main : IO Unit := do
  IO.println "mask\tget\tids\tnext"
  for mask in List.range 256 do
    let target : List Candidate :=
      [⟨0, 1, mask.testBit 0⟩, ⟨0, 2, mask.testBit 1⟩, ⟨0, 3, mask.testBit 2⟩]
    let rows := if mask.testBit 3 then ⟨1, 2, true⟩ :: target else target
    let start := mask / 16 % 4
    let cursor := if start = 0 then none else some start
    let result := list rows 0 cursor (mask / 64)
    let found := (get rows 0 2).isSome
    let items := if result.items.isEmpty then "-" else String.intercalate "," (result.items.map name)
    IO.println s!"{mask}\t{found}\t{items}\t{name (result.next.getD 0)}"
