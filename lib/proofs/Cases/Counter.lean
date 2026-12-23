-- SPDX-License-Identifier: MPL-2.0

import Foundation.Counter

/- Each row gives the same instrument two reporting opportunities. A dash
   means no observation or no justified answer. Keep zero as a number. -/
def main : IO Unit := do
  IO.println "before\tafter\tnanos\tperSecond"
  let readings : List (Option Nat) := [none, some 0, some 1, some 3, some 30, some (2^64-1)]
  let render := fun (v : Option Nat) => (v.map toString).getD "-"
  for a in readings do
    for b in readings do
      for elapsed in [0, 1, 500000000, 1000000000, 1500000000, 1999999999, 2000000000, 3000000000] do
        let answer := Counter.pair a b elapsed 2000000000
        IO.println s!"{render a}\t{render b}\t{elapsed}\t{render answer}"
