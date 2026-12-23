-- SPDX-License-Identifier: MPL-2.0

import Split
open Split

def slotName : Option Slot → String
  | none => "refuse"
  | some .free => "free"
  | some .observed => "observed"
  | some (.reserved n b) => (if b then "answered-" else "reserved-") ++ toString n
  | some (.retiring n) => "retiring-" ++ toString n

def destinationName : Target → String
  | .action => "action"
  | .state => "state"
  | .result => "result"

-- The first two events are an independent status and an admission.
-- Another update of the status follows each sequence of replies.
def histories : List (String × List Bool) :=
  [("waiting", []), ("rebooting", [false]), ("failed", [false]),
   ("running", [true]), ("closed", [true, false]), ("rewritten", [true, false, true])]

def main : IO Unit := do
  IO.println "check\tcase\tinput\tcontext\tdecision"
  for s in [Slot.free, .observed, .reserved 7 false, .reserved 7 true, .retiring 7] do
    for (op, label) in [(Change.create, "create"), (.update, "update"), (.delete, "delete")] do
      for (cause, name) in [(Cause.admission, "admission"), (.observation, "observation"),
          (.answer 7, "answer-7"), (.answer 8, "answer-8")] do
        IO.println s!"slot\t{slotName (some s)}\t{label}\t{name}\t{slotName (advance s 11 op cause)}"
  let r : Requests.Request := ⟨10, 7, 1, 9, [3, 5], 3600⟩
  for (name, phases) in histories do
    let mut entries : List (Entry Unit) := [⟨1, .create, .observation, ()⟩, ⟨7, .create, .admission, ()⟩]
    let mut events : List Output := []
    for run in phases do
      let op := if events.isEmpty then Change.create else Change.update
      entries := entries ++ [⟨7, op, .answer 1, ()⟩]
      events := events ++ [⟨7, 1, run, true⟩]
    entries := entries ++ [⟨1, .update, .observation, ()⟩]
    events := events ++ [⟨1, 1, false, false⟩]
    for (row, pos) in (entries.map showEntry).zipIdx do
      let cause := (row.link.map toString).getD "-"
      IO.println s!"row\t{name}\t{pos}\t{destinationName row.target}\t{cause}"
    for a in [false,true] do
      for b in [false,true] do
        let stage := Requests.follow (r.rename (fun _ => 11)) .waiting (events.map (event r 11))
        let decision := Requests.authority (r.rename (fun _ => 11)) stage 1 1 (a && b)
        let answer := match decision with
          | none => "-"
          | some (who, grant) => toString who ++ "/" ++ String.intercalate "," (grant.map toString)
        IO.println s!"delegate\t{name}\t{a}\t{b}\t{answer}"
