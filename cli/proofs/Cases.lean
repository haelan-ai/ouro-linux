-- SPDX-License-Identifier: MPL-2.0

import Dispatch
open Dispatch

/-- Two directories can offer the same command. Vary each match,
    the kind of name, the depth and the shell's completion request.
    Compare the resulting child process with the Rust planner. -/
def main : IO Unit := do
  IO.println "case\tprogram\tdepth\tindex\targuments"
  for i in List.range 1024 do
    let name := if i.testBit 8 then
        (if i.testBit 7 then "--flag" else "help")
      else (if i.testBit 7 then "navigate" else "garden")
    let args := if i.testBit 3 then
        (if name == "navigate" then ["why", "network/resolvable", "--limit", "16"]
          else ["leaf", "two words", "--x"])
      else []
    let index := if i.testBit 9 then 0 else 3
    let q : Request := ⟨name, args, i.testBit 2, !(i.testBit 6), some index, i % 4⟩
    let programs : List Candidate :=
      [⟨if i.testBit 4 then name else "fern", "beside"⟩,
       ⟨if i.testBit 5 then name else "rose", "path"⟩]
    let reserved := fun (word : String) => word == "help" || word == "navigate"
    match route reserved q programs with
    | none => IO.println s!"{i}\t-\t-\t-\t-"
    | some child =>
      let adjusted := (child.index.map toString).getD "-"
      let words := if child.args.isEmpty then "-" else String.intercalate "|" child.args
      IO.println s!"{i}\t{child.path}\t{child.depth}\t{adjusted}\t{words}"
