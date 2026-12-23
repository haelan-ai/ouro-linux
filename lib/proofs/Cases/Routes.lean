-- SPDX-License-Identifier: MPL-2.0
import Client.Routes
open Routes

-- Valve 0, room 1, note 2, change 3. The note refers to the valve
-- twice. Only one of the two fields cites it as evidence.
private def edges : List Edge :=
  [⟨1,0,.member⟩, ⟨2,0,.reference⟩, ⟨2,0,.cause⟩, ⟨3,0,.change⟩]

def main : IO Unit := do
  IO.println "mask\tlinks\tmembers\treferences\tmore\twhy\thistory"
  for m in List.range 256 do
    let read := answer m.testBit (fun n => m.testBit (n+4)) edges
    let incoming := read 0 .references
    let first := s!"{m}\t{(read 2 .links).length}\t{(read 1 .members).length}\t{incoming.length}"
    IO.println s!"{first}\t{decide (1 < incoming.length)}\t{(read 2 .why).length}\t{(read 0 .history).length}"
