-- SPDX-License-Identifier: MPL-2.0

import Engine.Live

open Live

-- Two proposals for the same pair of rooms. Each can be refused at either
-- room, repeat a destination, or present the rooms in reverse order.
def proposal (bits value : Nat) : List Edit :=
  let east := Edit.mk 0 value (bits.testBit 0)
  let west := Edit.mk (if bits.testBit 2 then 0 else 1) value (bits.testBit 1)
  if bits.testBit 3 then [west, east] else [east, west]

def main : IO Unit := do
  IO.println "mask\tfirst\tsecond\teast\twest\tdecisions\tnotices"
  for mask in List.range 256 do
    let start : System (Nat → Nat) := {value := fun _ => 0}
    let a := submit start (judge (proposal mask 1)) 1 2
    let b := submit a (judge (proposal (mask / 16) 2)) 1 2
    let [second, first] := b.history | throw (IO.userError "missing decision")
    let notices := (b.history.filter Receipt.accepted).length * 2
    IO.println s!"{mask}\t{first.accepted}\t{second.accepted}\t{b.value 0}\t{b.value 1}\t{b.history.length}\t{notices}"
