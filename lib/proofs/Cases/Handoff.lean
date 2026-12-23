-- SPDX-License-Identifier: MPL-2.0
import Engine.Upgrade
open Upgrade.Handoff

def main : IO Unit := do
  IO.println "case\tchange\ttransition\tbulk\tessential\tsend\tdecision"
  for i in List.range 36 do
    let phase := match i % 3 with
      | 0 => Phase.serving
      | 1 => Phase.preparing
      | _ => Phase.quiescing
    let answer := match i / 3 % 3 with
      | 0 => Answer.silence
      | 1 => Answer.receipt 7
      | _ => Answer.refusal
    let decision := match decideStep answer (i / 9 % 2 == 1) with
      | .observe => "observe"
      | .confirmed id => toString id
      | .rejected => "rejected"
      | .unconfirmed => "unconfirmed"
    let send := (dispatch (i >= 18)).2
    IO.println s!"{i}\t{admits phase .change}\t{admits phase .transition}\t{admits phase .bulkRead}\t{admits phase .essential}\t{send}\t{decision}"
