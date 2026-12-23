-- SPDX-License-Identifier: MPL-2.0

import Ring.Inventory

open Inventory

/-- Vary two grants independently for two programs. The last case puts
    the second program under a different identity. -/
def sample (i : Nat) : Option (List Row) :=
  let fault := i % 8
  let a : Row := { name := 1, user := 1, reads := i.testBit 3, delegates := i.testBit 4 }
  let b : Row := { name := 2, user := if fault = 7 then 2 else 1,
                   reads := i.testBit 5, delegates := i.testBit 6, valid := fault != 4 }
  let expected := if fault = 5 then [a, b, a] else [a, b]
  let files := match fault with
    | 1 => [a]
    | 2 => [a, { b with variant := 1 }]
    | 3 => [a, b, { b with name := 3 }]
    | 6 => []
    | _ => [b, a]
  check expected files

def main : IO Unit := do
  IO.println "case\tadmitted\tread\tdelegate"
  for i in List.range 128 do
    let result := sample i
    let rows := result.getD []
    IO.println s!"{i}\t{result.isSome}\t{holds rows 1 Row.reads}\t{holds rows 1 Row.delegates}"
