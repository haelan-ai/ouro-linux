-- SPDX-License-Identifier: MPL-2.0

import Engine.Release
open Definitions Release

private def root : Key := ⟨"foundation","count",1⟩
private def unit : Key := ⟨"garden","pulses",1⟩
private def target : Foundation.Key := (0, 1)
private def base : Catalog := [⟨⟨"release",root,"Count",[]⟩,0⟩]

def main : IO Unit := do
  IO.println "mask\tlaunched\tsee\toperate"
  for mask in List.range 256 do
    let parent := if mask.testBit 2 then { root with version := 2 } else root
    let term : Proposal := ⟨"release",unit,"Pulses",[parent]⟩
    let batch := if mask.testBit 3 then [term,term] else [term]
    let person := if mask.testBit 4 then 0 else 1
    let rights : List Systems.Right :=
      (if mask.testBit 5 then [.see target] else []) ++
      (if mask.testBit 6 then [.operate target] else [])
    let plan : Plan := ⟨[batch], [(person,rights)]⟩
    let policy : Library.Policy := {
      grants := { publish := fun _ k => k == unit && mask.testBit 1, read := fun _ _ => true }
      valid := fun _ _ => true }
    let allowed := launch policy base plan 0 (mask.testBit 0) (fun _ => !(mask.testBit 7))
    let has := fun r => allowed.any (fun b => Systems.allows b.grants [1] r)
    IO.println s!"{mask}\t{allowed.isSome}\t{has (.see target)}\t{has (.operate target)}"
