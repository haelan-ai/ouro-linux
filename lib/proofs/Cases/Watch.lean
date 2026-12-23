-- SPDX-License-Identifier: MPL-2.0

import Client.Watch
open Watch

-- The two collections may contain records with the same identifier.
private structure Item where
  collection : Nat
  id : String

private def frame (id : String) : Nat → Frame Item Item
  | 0 => .whole []
  | 1 => .whole [⟨0, id⟩]
  | 2 => .part [⟨0, id⟩] false
  | 3 => .part [⟨0, id⟩] true
  | 4 => .change ⟨0, id⟩
  | 5 => .timeout
  | 6 => .interrupted
  | _ => .whole [⟨1, id⟩]

private def describe : Reply Item Item → String
  | .buffered => "-"
  | .snapshot rows => "s" ++ String.join (rows.map Item.id)
  | .change event => "u" ++ event.id
  | .timeout => "t"
  | .failed => "x"

-- All four-step traces over the eight inputs. Three low bits select the
-- first input. Letters track the position in the trace, so a dropped
-- or reordered part changes the answer even when the count stays equal.
def main : IO Unit := do
  IO.println "mask\tfirst\tsecond\tthird\tfourth"
  let scope : Scope Item Item := ⟨(·.collection == 0), (·.collection == 0)⟩
  for mask in List.range 4096 do
    let frames := ["a", "b", "c", "d"].zipIdx.map fun (id, i) =>
      frame id ((mask >>> (3 * i)) % 8)
    let replies := (run scope start frames).2
    IO.println (String.intercalate "\t" (toString mask :: replies.map describe))
