-- SPDX-License-Identifier: MPL-2.0

import Addresses
open Addresses

def main : IO Unit := do
  IO.println "layout\tmask\treverse\tquery\tlatest\tconcrete"
  let s : Subject := ⟨1, 2⟩
  for layout in [1, 2, 3, 4] do
    for mask in List.range 16 do
      let rows : List Entry := [
        ⟨s, 2, none, mask.testBit 0, 0⟩,
        ⟨s, 2, some layout, mask.testBit 1, 1⟩,
        ⟨s, 10, some layout, mask.testBit 2, 1⟩,
        ⟨s, 3, some 5, mask.testBit 3, 2⟩,
        ⟨⟨0, 2⟩, 99, some layout, true, 1⟩,
        ⟨⟨1, 3⟩, 99, none, true, 0⟩]
      for reverse in [false, true] do
        let xs := if reverse then rows.reverse else rows
        for (key, facet) in [("subject", none), ("primary", some layout), ("other", some 5)] do
          let q : Query := ⟨s, facet⟩
          let version := latest q xs
          let exact := xs.any fun t => decide (accepts q t) && t.facet == facet &&
            version == t.version + 1
          let found := if version == 0 then "-" else "v" ++ toString (version - 1)
          IO.println (String.intercalate "\t" [toString layout, toString mask,
            toString reverse, key, found, toString exact])
