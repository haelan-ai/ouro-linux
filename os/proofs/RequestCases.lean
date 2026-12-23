-- SPDX-License-Identifier: MPL-2.0

import Requests
open Requests

/- Independent observations of one admitted request. A deletion or a
   disconnect closes the admission just like a terminal reply. -/
def histories (r : Request) : List (String × List Event) :=
  let run : Event := ⟨r.result, r.id, r.writer, true⟩
  let close := { run with running := false }
  let other := { run with result := r.result + 1 }
  let otherId := { run with id := r.id + 1 }
  let foreign := { run with writer := r.writer + 1 }
  [("waiting", []), ("running", [run]), ("progress", [run, run]),
   ("other-type", [other]), ("other-id", [otherId]), ("foreign", [foreign]),
   ("unrelated", [run, { other with running := false }]),
   ("done", [close]), ("finished", [run, close]),
   ("rewritten", [run, close, run]), ("recreated", [run, close, run]),
   ("reconnected", [run, close, foreign])]

def main : IO Unit := do
  IO.println "catalog\thistory\ttime\twriter\tallowed\tcaller\tgrant"
  for catalog in [0, 1] do
    let r : Request := ⟨catalog * 10, 7, 1, 9, [3, 5], 10⟩
    for (name, events) in histories r do
      for time in [9, 10, 11] do
        for writer in [1, 2] do
          for allowed in [false, true] do
            let value := authority r (follow r .waiting events) time writer allowed
            let (caller, grant) := match value with
              | some (who, rights) => (toString who, String.intercalate "," (rights.map toString))
              | none => ("-", "-")
            IO.println (String.intercalate "\t" [toString catalog, name, toString time,
              toString writer, toString allowed, caller, grant])
