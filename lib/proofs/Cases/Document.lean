-- SPDX-License-Identifier: MPL-2.0
import Foundation.Document
open Document

private def ids : List Id :=
  ["garden.Valve.v1.configuration", "garden.east.Valve.v1.configuration"].flatMap fun ty =>
    [⟨ty, none, by decide⟩, ⟨ty, some "west", by decide⟩, ⟨ty, some "east", by decide⟩]

def main : IO Unit := do
  IO.println "left\tright\tcanEditTogether"
  for a in ids.zipIdx do
    for b in ids.zipIdx do
      IO.println s!"{a.2}\t{b.2}\t{decide (key a.1 ≠ key b.1)}"
