-- SPDX-License-Identifier: MPL-2.0

import Client.Submission
open Submission
open Intake (Stage)

-- The two possible requests have the same name in different collections.
private abbrev Key := Nat × Nat
private def request : Key := (1, 1)

private def delivery : Nat → Delivery Key
  | 1 => .interrupted false
  | 2 => .interrupted true
  | 3 => .received false [] none
  | 4 => .received false [request] (some request)
  | 5 => .received true [] none
  | 6 => .received true [] (some request)
  | _ => .received true [request] (some request)

private def decision (pending : Bool) : Decision Key → String
  | .notSent => "not-sent"
  | .unknown => "unknown"
  | .refused => "refused"
  | .accepted _ => if pending then "pending" else "accepted"

private def observation : Nat → Option Stage
  | 1 => some .waiting
  | 2 => some .running
  | 3 => some .acknowledged
  | 4 => some .done
  | 5 => some .failed
  | 6 => some .closed
  | 7 => some .expired
  | _ => none

private def label : Option Stage → String
  | none => "-"
  | some .waiting => "waiting"
  | some .running => "running"
  | some .acknowledged => "acknowledged"
  | some .done => "done"
  | some .failed => "failed"
  | some .closed => "closed"
  | some .expired => "expired"

-- Cross every delivery with both keys, all four pairs of disclosure
-- decisions and every possible stage, including no observation at all.
def main : IO Unit := do
  IO.println "mask\tsends\tdecision\tstage"
  for mask in List.range 1024 do
    let code := mask % 8
    let (sends, initial) := run (fun _ => delivery code) (submit (code != 0)) 0
    let pending := mask.testBit 9
    let answer := reported pending initial
    let key := if mask.testBit 3 then request else (2, 1)
    let stage := outcome answer key (mask.testBit 4) (mask.testBit 5) (observation ((mask >>> 6) % 8))
    IO.println s!"{mask}\t{sends}\t{decision pending answer}\t{label stage}"
