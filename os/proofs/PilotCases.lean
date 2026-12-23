-- SPDX-License-Identifier: MPL-2.0

import Pilot

open Pilot

/- Expected decisions are computed here from independent inputs. This
   program never opens a Rust file or consumes its answers. -/
def grants : List (List Line) :=
  let run (s : String) : Line := ⟨['x'], some s⟩
  let readOnly (s : String) : Line := ⟨['r'], some s⟩
  let both (s : String) : Line := ⟨['r','x'], some s⟩
  [[], [run "network.Resolve"], [run "network.Reset"],
   [run "network.Resolve", run "network.Reset"],
   [readOnly "network.Resolve"], [readOnly "network.Reset"],
   [run "network"], [readOnly "network"], [⟨['w'], some "network"⟩],
   [both "time"], [run "time.Query"], [readOnly "time.Query"],
   [both "network.child"], [⟨['r','w','x'], none⟩]]

def main : IO Unit := do
  IO.println "caller\tgrant\toperation\taddress\ttype\twriter\tlifetime\tclass\tdecision\treason"
  for original in examples do
    let some prior := selectBy originalWire examples (originalWire original)
      | throw (IO.userError "missing original entry")
    let some t := select examples (address original) | throw (IO.userError "missing entry")
    let seconds := if t.answer then "with request" else toString t.declared.seconds
    let role := if t.answer then "state" else "intent"
    for grant in grants do
      for op in ['r','w','x'] do
        let allowed := may t op grant
        unless may prior op grant == allowed do
          throw (IO.userError s!"permission changed between {originalWire prior} and {address t}")
        let why := if op != required t then "class" else if allowed then "granted" else "scope"
        IO.println (String.intercalate "\t" ["reader", String.intercalate " " (grant.map Line.render), toString op, address original, address t,
          toString t.declared.writer, seconds, role, toString allowed, why])
