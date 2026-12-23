-- SPDX-License-Identifier: MPL-2.0

import Continuity
open Continuity

def main (args : List String) : IO Unit := do
  if args == ["installation"] then
    IO.println "empty\treceipt\tindex\taccepted"
    for empty in [false, true] do
      for receipt in [0, 1, 2] do
        for index in [0, 1, 2] do
          let value (i : Nat) := if i == 0 then none else some i
          let ok := Installation.accepts empty (value receipt) (value index)
          IO.println s!"{empty}\t{receipt}\t{index}\t{ok}"
    return
  if args == ["handoff"] then
    IO.println "row\tdeclaration\tframe\tindex\taside\treceipt"
    for row in [false, true] do
      for schema in [false, true] do
        for frame in [false, true] do
          for index in [0, 1, 2] do
            for aside in [false, true] do
              let c : Handoff.Cut :=
                ⟨if row && schema then some ⟨1, 1, 7⟩ else none,
                 if frame then some 1 else none, if index == 0 then none else some index, aside⟩
              IO.println s!"{row}\t{schema}\t{frame}\t{index}\t{aside}\t{(Handoff.receipt c).isSome}"
    return
  IO.println "order\trelation\tpersist\tvalid\treverse\tvisible"
  for order in [0, 1, 2] do
    for relation in [0, 1, 2, 3] do
      for persist in [false, true] do
        for valid in [false, true] do
          for reverse in [false, true] do
            -- Same, changed unit, different address, or a role written
            -- into the declaration where the reader could infer it.
            let saved : Evidence := ⟨1, Navigation.publication none, 7⟩
            let contract := match relation with
              | 1 => 2
              | 3 => Navigation.publication (some .cause)
              | _ => Navigation.publication none
            let current : Claim := ⟨if relation == 2 then 2 else 1, contract, persist, valid⟩
            let found := restore saved current (if order == 2 then some 9 else none)
            let answer := found.map toString |>.getD "-"
            IO.println s!"{order}\t{relation}\t{persist}\t{valid}\t{reverse}\t{answer}"
  -- The order bit belongs only to the Rust runner. Both arrival orders
  -- must agree with this single decision for the complete offer.
  for mask in [:256] do
    let old : Upgrade.Schema := ⟨1, 1, 1, 1, [⟨1, 1, false⟩]⟩
    let unit := if mask.testBit 2 then 2 else 1
    let display := if mask.testBit 6 then 2 else 1
    let note := if mask.testBit 7 then [] else [⟨2, 1, true⟩]
    let next : Upgrade.Schema := ⟨2, 1, 1, display, ⟨1, unit, false⟩ :: note⟩
    let readers := if mask.testBit 1 then [1] else []
    let saved := Upgrade.checkpoint old next readers (!(mask.testBit 4)) [7]
    let offered := mask.testBit 5
    let finished := mask.testBit 3 && saved.isSome
    let ready := Upgrade.confirmed offered false [finished]
    IO.println s!"upgrade\t{mask}\t{offered && finished}\t{ready}"
