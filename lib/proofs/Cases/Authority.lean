-- SPDX-License-Identifier: MPL-2.0

import Ring.Authority
open Authority

-- Two independent questions. Can a new meter take a particular slot?
-- May a three-party delegation read another collection?
private def scope (missing explicit : Bool) : Reach :=
  if missing then .absent else if explicit then .named else .broad

def main : IO Unit := do
  IO.println "mask\tknown\tclaimed\tread"
  for m in List.range 1024 do
    let live : Credential := ⟨1, 1⟩
    let shown : Credential := ⟨1, if m.testBit 0 then 2 else 1⟩
    let s : Ownership.State := {
      eligible := fun _ => !(m.testBit 1)
      owner := if m.testBit 2 then some 0 else none
      generation := if m.testBit 2 then 1 else 0
    }
    let taken := (claim (some live) shown s).2.isSome
    let chain := [scope (m.testBit 3) (m.testBit 6),
                  scope (m.testBit 4) (m.testBit 7),
                  scope (m.testBit 8) (m.testBit 9)]
    let read := delegated (m.testBit 5) chain
    IO.println s!"{m}\t{recognizes (some live) shown}\t{taken}\t{read}"
