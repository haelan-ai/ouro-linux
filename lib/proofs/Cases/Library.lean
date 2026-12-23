-- SPDX-License-Identifier: MPL-2.0

import Foundation.Library
open Definitions Library

private def root : Key := ⟨"foundation", "measurement", 1⟩
private def volume : Key := ⟨"garden", "volume", 1⟩
private def liter : Key := ⟨"garden", "liter", 1⟩
private def base : Catalog := [⟨⟨"release",root,"Measurement",[]⟩,0⟩]

/- A unit requires a quantity. Changing the classification of its parent
   to a refinement leaves that parent valid on its own. -/
private def policy (mask : Nat) : Policy where
  grants := {
    publish := fun _ k => if k == volume then mask.testBit 0 else k == liter && mask.testBit 1
    read := fun _ k => k == root && mask.testBit 2
  }
  valid := fun c p => if p.key == volume then p.uses == [root] else
    p.key == liter && p.uses == [volume] && (lookup c volume).isSome && !mask.testBit 3

def main : IO Unit := do
  IO.println "mask\taccepted\tquantity\tunit"
  for mask in List.range 128 do
    let a : Proposal := ⟨"author",volume,"Volume",[root]⟩
    let parent := if mask.testBit 6 then {volume with version := 2} else volume
    let b : Proposal := ⟨"author",liter,"Liter",[parent]⟩
    let items := (if mask.testBit 4 then [b,a] else [a,b]) ++ if mask.testBit 5 then [a] else []
    let out := publish (policy mask) base items
    let yes := acceptedBatch (policy mask) base items
    IO.println s!"{mask}\t{yes}\t{(lookup out volume).isSome}\t{(lookup out liter).isSome}"
