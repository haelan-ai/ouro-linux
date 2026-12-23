-- SPDX-License-Identifier: MPL-2.0

import Rollback

open Rollback

def base : Checkpoint := ⟨1, [⟨7, some ⟨.answer 1, 1⟩⟩, ⟨8, some ⟨.observation, 1⟩⟩]⟩

def edits : List (String × List Write) := [
  ("unchanged", []),
  ("update", [⟨7, some ⟨.answer 1, 2⟩⟩]),
  ("remove", [⟨7, none⟩]),
  ("reuse", [⟨7, none⟩, ⟨7, some ⟨.answer 2, 1⟩⟩]),
  ("replace", [⟨7, none⟩, ⟨7, some ⟨.observation, 1⟩⟩])]

def rendered : Option (Display × Row) → String
  | none => "-"
  | some (address, row) =>
    let label := match address with
      | .mixed => "mixed"
      | .result => "result"
      | .observation => "observation"
    let why := match row.origin with
      | .observation => "observed"
      | .answer n => if n == 1 then "first" else "second"
    let phase := if row.value == 1 then "running" else "done"
    s!"{label}/{why}/{phase}"

def main : IO Unit := do
  IO.println "check\tcase\tinput\tcontext\tdecision"
  let newest := advance base [⟨7, none⟩]
  for compatible in [false, true] do
    let reader : Reader := ⟨if compatible then 1 else 2, true, false⟩
    for fresh in [false, true] do
      for intact in [false, true] do
        for empty in [false, true] do
          let offered := if fresh then newest else base
          let ok := (recover reader newest offered intact empty).isSome
          IO.println s!"recover\t{compatible}\t{fresh}\t{intact}/{empty}\t{ok}"
  for name in ["upgrade", "other"] do
    for (edit, writes) in edits do
      for separate in [false, true] do
        for allowed in [false, true] do
          let reader : Reader := ⟨1, separate, allowed⟩
          let trial : Reader := ⟨1, !separate, !allowed⟩
          let some pin := restart base [(trial, writes), (reader, [])]
            | throw (IO.userError "compatible reader refused")
          for id in [7,8] do
            IO.println s!"{name}\t{edit}\t{id}\t{separate}/{allowed}\t{rendered (read reader pin id)}"
