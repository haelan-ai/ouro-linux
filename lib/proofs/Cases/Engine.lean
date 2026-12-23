-- SPDX-License-Identifier: MPL-2.0

import Engine.Transitions
open Foundation (Key)
open Systems Transitions

private def root : Key := (0, 1)
private def target : Key := (1, 1)

def main : IO Unit := do
  IO.println "grant\tlink\troute\tvalid\trevoke\tfirst\tsecond\tvalue\tdecisions"
  for mask in List.range 32 do
    let grant := mask.testBit 0
    let link := mask.testBit 1
    let route := mask.testBit 2
    let valid := mask.testBit 3
    let revoke := mask.testBit 4
    let facts : World := [.entry root, .entry target, .member root target,
      .grant 0 (.see root), .grant 0 (.see target), .grant 0 (.operate root)]
      ++ (if grant then [.grant 0 (.operate target)] else [])
      ++ (if link then [.grant 0 (.link root target)] else [])
    let s : State := ⟨facts, fun _ => false, fun _ => false, []⟩
    let r : Request := ⟨[0], target, if route then some root else none, true, valid⟩
    let after := Transitions.apply s r
    let now := if revoke then withdraw after 0 target else after
    let close := { r with value := false, valid := true }
    let final := Transitions.apply now close
    let row := s!"{grant}\t{link}\t{route}\t{valid}\t{revoke}\t{admit s r}\t{admit now close}"
    IO.println s!"{row}\t{final.data target}\t{final.trace.length}"
