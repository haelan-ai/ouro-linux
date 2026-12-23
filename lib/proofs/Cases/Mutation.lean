-- SPDX-License-Identifier: MPL-2.0

import Engine.Mutation
open Mutation

-- The same address can outlive a writer, a value and several obligations.
-- Compare every combination of two holders, a wrong participant, stale
-- revisions, an earlier occupant and a late attempt to edit the result.
def main : IO Unit := do
  IO.println "mask\twithdrew\tfinished\trecreated\tedited\tversion\tfrozen\tpending"
  for m in List.range 512 do
    let s := step {} .create
    let s := if m.testBit 8 then step (step s (.withdraw s.version)) .create else s
    let s := if m.testBit 0 then step s (.hold s.version 1 1) else s
    let s := if m.testBit 1 then step s (.edit s.version) else s
    let s := if m.testBit 5 then step s (.hold s.version 2 2) else s
    let withdraw := candidate s (.withdraw (if m.testBit 2 then 0 else s.version))
    let s := withdraw.getD s
    let finish := if m.testBit 0 then
      candidate s (.finish (if m.testBit 4 then 0 else s.version) 1 (if m.testBit 3 then 3 else 1))
      else none
    let s := finish.getD s
    let s := if m.testBit 5 && m.testBit 6 then step s (.finish s.version 2 2) else s
    let create := candidate s .create
    let s := create.getD s
    let edit := candidate s (.edit (if m.testBit 7 then 1 else s.version))
    let s := edit.getD s
    IO.println s!"{m}\t{withdraw.isSome}\t{finish.isSome}\t{create.isSome}\t{edit.isSome}\t{s.version}\t{s.frozen}\t{s.holders.length}"
