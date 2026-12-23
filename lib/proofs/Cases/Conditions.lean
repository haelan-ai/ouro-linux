-- SPDX-License-Identifier: MPL-2.0

import Client.Watch
open Watch.Conditions

private def message : Nat → Message
  | 0 => .condition
  | 1 => .change
  | 2 => .timeout
  | _ => .disconnected

private def showProgress : Progress → String
  | .remaining n => toString n
  | .unknown => "?"
  | .closed => "x"

-- The low two bits select an unknown count or zero, one or two reports.
-- Follow the receiver after every step. A transient claim of completeness
-- matters even when two receivers ultimately close in the same state.
def main : IO Unit := do
  IO.println "mask\topening\tfirst\tsecond\tthird\tfourth"
  for mask in List.range 1024 do
    let count := match mask % 4 with
      | 0 => none
      | n + 1 => some n
    let mut state := afterRows count
    let mut line := toString mask ++ "\t" ++ showProgress state
    for i in [1:5] do
      state := advance state (message ((mask >>> (2 * i)) % 4))
      line := line ++ "\t" ++ showProgress state
    IO.println line
