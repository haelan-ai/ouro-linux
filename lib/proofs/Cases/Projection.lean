-- SPDX-License-Identifier: MPL-2.0

import Ring.Projection
open Projection

-- One ordinary read includes tracking. A delegated refusal removes the
-- second read even if the program itself could have inspected the report.
private def shown (present read target sensitive : Bool) (value revision : Nat) :=
  if present then project ⟨read, read, read, false, true, target⟩ ⟨value, sensitive, revision⟩
  else none

private def columns (v : Option View) : String :=
  let value := ((v.bind View.note).getD 0)
  let link := (v.map View.linked).getD false
  let version := (v.bind View.revision).getD 0
  s!"{value}\t{link}\t{version}"

def main : IO Unit := do
  IO.println "mask\tbefore\tlink\trevision\tafter\tlink\trevision\tnotice"
  for m in List.range 1024 do
    let bit := m.testBit
    let a := shown (bit 6) (bit 0) (bit 3) (bit 2) 1 1
    let b := shown (bit 7) (bit 1 && !bit 9) (bit 4) (bit 2)
      (if bit 5 then 2 else 1) (if bit 8 then 2 else 1)
    let notice := match difference a b with
      | none => "quiet"
      | some .lost => "lost"
      | some (.appeared _) => "appeared"
      | some (.changed _) => "changed"
    IO.println s!"{m}\t{columns a}\t{columns b}\t{notice}"
