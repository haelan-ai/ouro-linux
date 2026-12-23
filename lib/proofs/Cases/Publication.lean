-- SPDX-License-Identifier: MPL-2.0

import Engine.Publication

open Publication

/-- Exercise two applications, the delivery after each acceptance, the
    retry before the second decision and a final background retry. -/
def main : IO Unit := do
  IO.println "case\tadmitted\tvisible\twaiting"
  for i in List.range 64 do
    let first := decide ({} : Stream Nat) (if i.testBit 0 then some 1 else none)
    let before := publish (publish first (i.testBit 1)) (i.testBit 2)
    let second := if before.waiting.isSome then before else
      publish (decide before (if i.testBit 3 then some 2 else none)) (i.testBit 4)
    let last := publish second (i.testBit 5)
    let encode := fun (xs : List (Entry Nat)) => xs.foldl (fun n e => n * 10 + e.evidence) 0
    IO.println s!"{i}\t{encode last.admitted}\t{encode last.visible}\t{last.waiting.isSome}"
