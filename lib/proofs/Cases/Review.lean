-- SPDX-License-Identifier: MPL-2.0

import Client.Review

open Review

/-- Change the two votes independently, vary proposal order, then
    exchange the questions, edit the active configuration or change
    the first answer before publication. -/
def main : IO Unit := do
  IO.println "case\tinstalled"
  for i in List.range 64 do
    let first := if i.testBit 2 then 1 else 0
    let prepare := fun key owner => (⟨key, .setting owner (10 * (owner + 1)), 1, 1⟩ : Question)
    let batch := [prepare 0 first, prepare 1 (1 - first)]
    let observed : Evidence := fun key => do
      let q ← batch[key]?
      let other ← batch[1 - key]?
      let replacement := i.testBit 5 && key == 0
      let changed := if i.testBit 3 then { q with document := other.document, proposalRevision := 2 } else q
      let final := if replacement then { changed with verdictRevision := 2 } else changed
      let owner := if key == 0 then first else 1 - first
      return ⟨final, i.testBit owner && !replacement⟩
    let current := if i.testBit 4 then 2 else 1
    let installed := (finish batch 1 current observed).isSome
    IO.println s!"{i}\t{installed}"
