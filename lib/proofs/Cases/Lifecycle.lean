-- SPDX-License-Identifier: MPL-2.0

import Ring.Observation
open Lifecycle Observation

private def attempt (schema : Schema) (s : State) (a : Access) (op : Action) :=
  (step schema s ⟨a, op⟩, admit schema s ⟨a, op⟩)

-- Each observation compares the new projection with the last poll.
-- Include both payload and tracking metadata in the comparison output.
private def read (g : Grants) (before after : State) : String :=
  let snap := project g after
  let changed := (poll (project g before) snap).isSome
  let data := snap.field.elim "-" toString
  let tracking := snap.status.elim "-" fun t =>
    s!"{t.version}/{t.pending}/{t.expired}/{t.withdrawn}"
  s!"{changed}/{snap.visible}/{data}/{tracking}"

def main : IO Unit := do
  IO.println "mask\thold\tedit\tupdate\tclock\twithdraw\tfrozen\tfinish\tremove\tend\treuse\told"
  for mask in List.range 2048 do
    let bit := mask.testBit
    let schema : Schema := ⟨bit 1, some 2⟩
    let editor : Access := { track := true, write := true, remove := bit 4, clock := true }
    let worker : Access := { actor := 1, track := true, finalize := bit 0 }
    let g : Grants := ⟨bit 7, bit 8, bit 9⟩
    let start := step schema {} ⟨editor, .create 1⟩
    let (held, ok) := attempt schema start worker (.hold start.version)
    let actor := { editor with write := bit 10 }
    let version := if bit 3 then start.version else held.version
    let change := if bit 2 then Action.report 2 else .replace version 2
    let (edited, edit) := attempt schema held actor change
    let timed := step schema edited ⟨editor, .advance (if bit 6 then 2 else 1)⟩
    let (frozen, retired) := attempt schema timed editor (.withdraw timed.version)
    let closer := if bit 5 then worker else { worker with actor := 2 }
    let (finished, done) := attempt schema frozen closer (.finish frozen.version)
    let (last, removed) := attempt schema finished editor (.remove finished.version)
    let (next, reused) := attempt schema last editor (.create 3)
    let delayed := admit schema next ⟨editor, .replace start.version 4⟩
    let first := s!"{mask}\t{ok}\t{edit}\t{read g start edited}\t{read g edited timed}"
    let second := s!"{retired}\t{read g timed frozen}\t{done}\t{removed}\t{read g frozen last}"
    IO.println s!"{first}\t{second}\t{reused}\t{delayed}"
