-- SPDX-License-Identifier: MPL-2.0
import ReadOnly

open ReadOnly

def main : IO Unit := do
  for (label, source) in [("archive", Backend.archive), ("node", Backend.node)] do
    for op in tools source do
      IO.println s!"{label}\t{op.name}"
