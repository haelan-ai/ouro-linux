-- SPDX-License-Identifier: MPL-2.0

import Architecture

open Architecture

-- Emit every abstract decision in the same order as the Rust comparison.
-- Include impossible placements so an exception in the wrong direction
-- is tested even when the current checkout has no such dependency.
private def roles : List (String × Role) := [
  ("protocol", .protocol), ("platform", .platform), ("controllers", .controllers),
  ("reasoning", .reasoning), ("clients", .clients), ("records", .records),
  ("tools", .tools)]

private def accessKinds : List (String × Access) := [
  ("gateway", .gateway), ("inner", .inner), ("exception", .exception)]

-- The two programs can have separate producers, share a producer or
-- lack a unique producer. Check the names as well as the decision.
private def owners : List (List String) :=
  [[], ["a"], ["b"], ["a", "b"]]

private def producers : IO Unit := do
  IO.println "first\tsecond\tplan"
  for first in owners do
    for second in owners do
      let resolve := fun (target : String) => if target = "first" then first else second
      let result := match plan resolve ["first", "second"] with
        | none => "refused"
        | some entries => String.intercalate "," (entries.map fun e => e.1 ++ "=" ++ e.2)
      IO.println (String.intercalate "\t"
        [String.intercalate "," first, String.intercalate "," second, result])

def main (args : List String) : IO Unit := do
  if args == ["producers"] then
    return ← producers
  IO.println "from\tto\taccess\tallowed"
  for (left, source) in roles do
    for (right, target) in roles do
      for (label, access) in accessKinds do
        let result := if allowed source target access then "1" else "0"
        IO.println (String.intercalate "\t" [left, right, label, result])
