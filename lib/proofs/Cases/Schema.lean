-- SPDX-License-Identifier: MPL-2.0

import Foundation.Schema
open Definitions Schema

/- One flag changes one fact. The two successful addresses differ only
   in the chosen observation facet. Compare with examples/compare/schema.rs. -/
def main : IO Unit := do
  IO.println "mask\tboot\tresolved\tclaimed"
  for mask in List.range 512 do
    let unit : Key := ⟨"garden", "drops", 1⟩
    let seed : Proposal := ⟨"release", measurement, "measurement", []⟩
    let actual := if mask.testBit 0 then {seed with title := "replacement"} else seed
    let term : Proposal := ⟨"garden", unit, "drops", [measurement]⟩
    let policy : Library.Policy := {
      grants := { publish := fun _ k => k != unit || !mask.testBit 1, read := fun _ _ => true }
      valid := fun _ _ => true
    }
    let boot := (bootstrap [seed] [actual,term] policy).isSome
    let state : Key := ⟨"foundation", if mask.testBit 8 then "state" else "telemetry", 1⟩
    let action : Key := ⟨"foundation","action",1⟩
    let percent : Key := ⟨"foundation","percent",1⟩
    let read : Lookup := fun k =>
      if k = measurement then some .measurement
      else if k = count then some (.quantity measurement)
      else if k = state then some (.facet .observation)
      else if k = action then some (.facet .request)
      else if k = unit then some (.unit count)
      else if k = percent then some (.unit ⟨"foundation","ratio",1⟩)
      else none
    let d : Description := {
      facet := if mask.testBit 4 then action else state
      role := .observation
      unit := if mask.testBit 2 then {unit with version := 2} else if mask.testBit 3 then percent else unit
      nature := if mask.testBit 6 then ⟨"garden","missing",1⟩ else measurement
      fields := if mask.testBit 5 then ["total","total"] else ["total"]
    }
    let resolved := boot && decide (resolves read d)
    let owner := if mask.testBit 7 then some 0 else none
    let claimed := boot && claim read d owner 1 == some 1
    IO.println s!"{mask}\t{boot}\t{resolved}\t{claimed}"
