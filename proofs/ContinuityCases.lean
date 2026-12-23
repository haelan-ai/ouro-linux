-- SPDX-License-Identifier: MPL-2.0

import Continuity
open Continuity

def main : IO Unit := do
  IO.println "order\trelation\tpersist\tvalid\treverse\tvisible"
  for order in [0, 1, 2] do
    for relation in [0, 1, 2] do
      for persist in [false, true] do
        for valid in [false, true] do
          for reverse in [false, true] do
            let saved : Evidence := ⟨1, 1, 7⟩
            let current : Claim := ⟨if relation == 2 then 2 else 1,
              if relation == 1 then 2 else 1, persist, valid⟩
            let found := restore saved current (if order == 2 then some 9 else none)
            let answer := found.map toString |>.getD "-"
            IO.println s!"{order}\t{relation}\t{persist}\t{valid}\t{reverse}\t{answer}"
