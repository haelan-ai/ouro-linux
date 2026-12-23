-- SPDX-License-Identifier: MPL-2.0

import Observations

def main : IO Unit := do
  IO.println "route\trow\tprevious\tcurrent\taccepted"
  for route in [0, 1, 2] do
    for row in [1, 2, 3] do
      for previous in [0, 1, 2] do
        for current in [0, 1, 2] do
          let optional := fun (n : Nat) => if n == 0 then none else some n
          let answer := Observations.accepts (optional route) row (optional previous) (optional current)
          IO.println s!"{route}\t{row}\t{previous}\t{current}\t{answer}"
