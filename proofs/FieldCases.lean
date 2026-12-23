-- SPDX-License-Identifier: MPL-2.0

import Fields
open Fields Definitions

private def paths : IO Unit := do
  let fact : Key := ⟨"foundation", "fact", 2⟩
  let label : Key := ⟨"foundation", "identifier", 1⟩
  let stem : Key := ⟨"garden", "stem", 1⟩
  let bouquet : Key := ⟨"florist", "bouquet", 1⟩
  let next : Key := ⟨"garden", "stem", 2⟩
  let propose (k : Key) (parents : List Key) : Proposal := ⟨k.publisher, k, k.subject, parents⟩
  let grants (mask : Nat) : Grants :=
    { publish := fun who k => decide (who = k.publisher)
      read := fun _ k => mask.testBit ([bouquet, stem, label, fact].idxOf k) }
  let old := run (grants 0) [] [propose fact [], propose label [fact], propose stem [label],
    propose bouquet [stem]]
  let later := run (grants 0) old [propose stem [], propose next [fact]]
  IO.println "grants\tbefore\tafter"
  for mask in List.range 16 do
    let showPath (c : Catalog) := String.intercalate "," ((lineage (grants mask) "reader" c
      bouquet c.length).map fun k => s!"{k.publisher}.{k.subject}.v{k.version}")
    IO.println s!"{mask}\t{showPath old}\t{showPath later}"

def main (args : List String) : IO Unit := do
  if args == ["lineage"] then return ← paths
  IO.println "reading\tcomparison\tmasked\tsample\tseries"
  let choices : List (String × Option Compare) :=
    [("default", none), ("change", some .change), ("sample", some .sample)]
  for reading in [false, true] do
    for (label, choice) in choices do
      for masked in [false, true] do
        let kind := policy reading choice
        IO.println (String.intercalate "\t" [toString reading, label, toString masked,
          toString (decide (kind = .sample)), toString (graph reading masked kind)])
