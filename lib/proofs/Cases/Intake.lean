-- SPDX-License-Identifier: MPL-2.0

import Engine.Admission
open Intake

private def label : Stage → String
  | .waiting => "waiting"
  | .acknowledged => "acknowledged"
  | .running => "running"
  | .done => "done"
  | .failed => "failed"
  | .closed | .expired => "unavailable"

def main : IO Unit := do
  IO.println "mask\tinstalled\tanswer\tdelegates"
  for m in List.range 2048 do
    let bit := m.testBit
    let first : Vote := ⟨1, bit 0, true⟩
    let second : Vote := ⟨2, bit 1, !bit 3⟩
    let votes := if bit 4 then [first, second, first] else [first, second]
    let installed := install votes 1 (if bit 2 then 2 else 1) 0 2
    let initial := if bit 6 then (if bit 5 then Stage.failed else Stage.done)
                   else (if bit 5 then Stage.running else Stage.waiting)
    let progress := if bit 10 then observe initial .acknowledged else initial
    let stage := if bit 9 then observe progress .running else progress
    let owner := if bit 7 then 2 else 1
    let now := if bit 8 then 10 else 9
    let answer := label (inspect stage 1 owner now 10)
    let grant := delegates stage 1 owner now 10 true true
    IO.println s!"{m}\t{installed}\t{answer}\t{grant}"
