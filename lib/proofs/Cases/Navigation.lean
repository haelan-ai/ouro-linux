-- SPDX-License-Identifier: MPL-2.0

import Client.Navigation

open Navigation Systems
open Foundation (Key)

private def a : Key := (0, 1)
private def b : Key := (1, 1)

-- The same target appears under one public membership and two labels.
-- A member must never make either private label visible.
private def edges : List Link :=
  [⟨a, 0, .member, b⟩, ⟨a, 1, .reference 0, b⟩, ⟨a, 1, .reference 1, b⟩]

private def grants (actor mask : Nat) : World :=
  let rights : List Right := [.see a, .see b, .inspect a, .link a b, .operate b]
  rights.zipIdx.filterMap fun (r,i) => if mask.testBit i then some (.grant actor r) else none

private def log : List Decision :=
  [⟨a, false, true, 3⟩, ⟨a, true, true, 2⟩, ⟨b, true, true, 2⟩, ⟨a, true, true, 2⟩]

def main : IO Unit := do
  IO.println "caller\tdelegate\tget\tlinks\treferences\tmore\tmembers\tdirect\trouted\thistory\twhy"
  for caller in List.range 64 do
    for delegate in List.range 65 do
      let c : Chain := if delegate == 64 then [0] else [0,1]
      let w := [.entry a, .entry b] ++ grants 0 caller ++ grants 1 delegate
      let permit : Permit := fun p _ => (if p == 0 then caller else delegate).testBit 5
      let shown := index w c edges
      let forward := (select shown a .links).length
      let back := select shown b .references
      let part := (select shown a .members).length
      let first := page back 0 1
      let archive := (history w c permit a log).length
      let cause := (why w c permit a log).isSome
      let access := allows w c (.operate b)
      let via := routed (expand w edges) c a b
      let row := s!"{caller}\t{delegate}\t{visible w c a}\t{forward}\t{back.length}\t{first.2}"
      IO.println s!"{row}\t{part}\t{access}\t{via}\t{archive}\t{cause}"
