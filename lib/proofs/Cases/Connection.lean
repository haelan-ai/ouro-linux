-- SPDX-License-Identifier: MPL-2.0

import Client.Connection
open Connection

private def receipt : Receipt := ⟨⟨1, 1⟩, 1, ⟨1, 1⟩⟩

-- The first route, session and Engine each have identifier 1. Vary the
-- route independently of every decision. Try both ways to miss a peer
-- match, another issuer with the same identity or another identity.
private def connection (mask : Nat) : Link :=
  let route := if mask.testBit 0 then 1 else 2
  let peer : Peer :=
    if mask.testBit 1 then receipt.peer
    else if mask.testBit 2 then ⟨2, 1⟩ else ⟨1, 2⟩
  let session := if mask.testBit 2 then 1 else 2
  let checked := if mask.testBit 3 then session else 1
  let engine := if mask.testBit 4 then receipt.engine else 2
  let evidence : Option Evidence :=
    if mask.testBit 8 then none else some ⟨checked, peer, engine⟩
  ⟨route, session, evidence⟩

-- A mismatch can be a different key or a new admission of the same key.
private def request (mask : Nat) : Work :=
  if mask.testBit 5 then receipt.work
  else if mask.testBit 3 then ⟨1, 2⟩ else ⟨2, 1⟩

private def bit (value : Bool) : Nat := if value then 1 else 0

def main : IO Unit := do
  IO.println "mask\tconnected\tcontinuous\tvisible"
  for mask in List.range 512 do
    let link := connection mask
    let work := request mask
    let access := connected receipt.peer link
    let live := continuous receipt link work
    let seen := observe receipt link work (mask.testBit 6) (mask.testBit 7) (some .done)
    IO.println s!"{mask}\t{bit access}\t{bit live}\t{bit seen.isSome}"
