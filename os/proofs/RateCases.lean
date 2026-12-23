-- SPDX-License-Identifier: MPL-2.0

import Rates

def main : IO Unit := do
  IO.println "before\tafter\tnanos\tperSecond"
  let values : List (Option Nat) := [none, some 0, some 1, some 3, some 30, some (2^64-1)]
  let showValue := fun (n : Option Nat) => (n.map toString).getD "-"
  for p in values do
    for c in values do
      for t in [0, 1, 500000000, 1000000000, 1500000000, 1999999999, 2000000000, 3000000000] do
        IO.println s!"{showValue p}\t{showValue c}\t{t}\t{showValue (Rates.rate p c t 2000000000)}"
