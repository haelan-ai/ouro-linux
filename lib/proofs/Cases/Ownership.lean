-- SPDX-License-Identifier: MPL-2.0

import Engine.Ownership
open Ownership Systems

private def target : Foundation.Key := (0, 1)

private def attempt (s : State) (proof : Option Handle) (w : World) (delegates : Chain) :
    State × Bool :=
  match proof with
  | none => (s, false)
  | some h => (report s h w delegates target, permits s h w delegates target)

def main : IO Unit := do
  IO.println "mask\tclaimed\twrote\tvisible\tsecond\tstale\treplaced\tlive"
  for mask in List.range 256 do
    let start : State := { eligible := fun p => mask.testBit p }
    let w : World := [0,1,2].filterMap fun p =>
      if mask.testBit (p + 2) then some (.grant p (.operate target)) else none
    let callers := if mask.testBit 5 then [2] else []
    let (held, a) := acquire start 0
    let (recorded, first) := attempt held a w callers
    let yielded := if mask.testBit 6 then a.elim recorded (giveUp recorded) else recorded
    let now := if mask.testBit 7 then setGrant yielded 0 false else yielded
    let (next, b) := acquire now 1
    let (again, stale) := attempt next a w callers
    let (last, replaced) := attempt again b w callers
    let row := s!"{mask}\t{a.isSome}\t{first}\t{live now}\t{b.isSome}"
    IO.println s!"{row}\t{stale}\t{replaced}\t{live last}"
