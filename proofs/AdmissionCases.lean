-- SPDX-License-Identifier: MPL-2.0

import Admission
open Admission Definitions

/- The store test receives raw schema text. The model receives the same
   requirements directly. No publication path is needed to run this side. -/
private def fact : Key := ⟨"foundation", "fact", 2⟩
private def label : Key := ⟨"foundation", "identifier", 1⟩
private def reading : Key := ⟨"foundation", "measurement", 1⟩
private def count : Key := ⟨"foundation", "count", 1⟩
private def packets : Key := ⟨"foundation", "packets", 1⟩
private def stem : Key := ⟨"garden", "label", 1⟩
private def tag : Key := ⟨"florist", "tag", 1⟩
private def drops : Key := ⟨"garden.units", "drops", 1⟩

private def role (p : Proposal) : Role :=
  if p.key == fact then .fact
  else if p.key == reading then .measurement
  else if p.key == count then .count
  else if p.key == drops || p.key == packets then .unit
  else .refinement

private def fixture (distribution : Bool) (mask : Nat) : Snapshot :=
  let grants : Grants := ⟨fun w k => decide (w = k.publisher), fun _ _ => false⟩
  let row (k : Key) (uses : List Key) : Proposal := ⟨k.publisher, k, k.subject, uses⟩
  let seed := [row fact [], row label [fact], row reading [], row count [reading]] ++
              (if distribution then [row packets [count]] else [])
  let added := [row stem [label], row tag [stem], row drops [count]]
  let live (k : Key) := k.publisher == "foundation" || mask.testBit ([stem, tag, drops].idxOf k)
  ⟨run grants (run grants [] seed) added, role, live⟩

def main : IO Unit := do
  let cases : List (String × List Requirement) :=
    [("bootstrap", [(label, .fact)]),
     ("chain", [(tag, .fact)]),
     ("wrong-root", [(tag, .measurement)]),
     ("next-meaning", [({tag with version := 2}, .fact)]),
     ("unit", [(drops, .unit)]),
     ("next-unit", [({drops with version := 2}, .unit)]),
     ("wrong-category", [(stem, .unit)]),
     ("distribution", [(packets, .unit)]),
     ("together", [(tag, .fact), (drops, .unit)])]
  IO.println "distribution\tactive\twriter\tcase\tadmitted"
  for distribution in [false, true] do
    for mask in List.range 8 do
      let snapshot := fixture distribution mask
      for writer in [false, true] do
        for (name, batch) in cases do
          IO.println s!"{distribution}\t{mask}\t{writer}\t{name}\t{admits snapshot writer batch}"
