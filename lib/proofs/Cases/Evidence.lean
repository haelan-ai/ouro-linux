-- SPDX-License-Identifier: MPL-2.0

import Foundation.Evidence
open Evidence

private def label : Assessment → String
  | .unresolved => "Unresolved"
  | .supported => "Supported"
  | .challenged => "Challenged"
  | .conflicting => "Conflicting"

-- Both records start at revision one. Only the diagnosis (0) can
-- reference the instrument (1). Each record has all three fields.
private def view (scenario : String) : View where
  engine := 0
  now := if scenario == "wait" then 2 else if scenario == "expired" then 3 else 0
  expires := fun _ => some 3
  revision := fun a =>
    if (a == 1 && scenario == "rewrite") || (a == 0 && scenario == "edited") then 2 else 1
  visible := fun s => s.address == 0 || (scenario != "hidden" && scenario != "untracked")
  references := fun a b => a == 0 && b == 1 && scenario != "revoke" && scenario != "absent"

def main : IO Unit := do
  IO.println "case\tclaim\tsource\tmask\tissued\tassessment"
  let fields : List Form := [.observation, .assertion, .hypothesis]
  for scenario in ["live", "wait", "expired", "rewrite", "revoke", "absent",
                   "hidden", "edited", "untracked"] do
    let initial := view (if scenario == "absent" then "absent" else "live")
    for (i, left) in fields.zipIdx.map Prod.swap do
      let claim : Statement := ⟨0, 0, 1, i, left⟩
      for (j, right) in fields.zipIdx.map Prod.swap do
        let source : Statement := ⟨0, 1, 1, j, right⟩
        for mask in [:4] do
          let sides := [true, false].filter fun support => mask.testBit (if support then 0 else 1)
          let cs := sides.filterMap fun side => issue initial ⟨claim, source, side⟩
          let result := assess (view scenario) claim cs
          IO.println s!"{scenario}\t{i}\t{j}\t{mask}\t{cs.length}\t{label result}"
