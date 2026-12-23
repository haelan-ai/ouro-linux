-- SPDX-License-Identifier: MPL-2.0

import Engine.Recovery
open Recovery

private def number : Cell → Nat
  | .live n | .recovered n => n
  | _ => 0

def main : IO Unit := do
  IO.println "mask\ta\tb"
  for m in List.range 1024 do
    let bit := m.testBit
    let a : Row := ⟨0, 1, true⟩
    let b : Row := ⟨1, 2, !bit 3⟩
    let batch := if bit 4 then [a, b, a] else [a, b]
    let rows := if bit 8 then batch.reverse else batch
    let before : Table := fun k =>
      if k == 0 && bit 0 && bit 5 then
        if bit 6 then .retired else .live 9
      else .untouched
    let evidence : Evidence := ⟨true, bit 0, bit 1, !bit 2⟩
    -- Before the writer opts in, a waiting snapshot changes no values.
    let waiting := if bit 7 then restore { evidence with persistent := false } before rows else before
    let after := restore evidence waiting rows
    let result := if bit 9 then restore evidence after rows else after
    IO.println s!"{m}\t{number (result 0)}\t{number (result 1)}"
