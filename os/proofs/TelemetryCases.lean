-- SPDX-License-Identifier: MPL-2.0

import Telemetry
open Telemetry

def main (args : List String) : IO Unit := do
  let catalogs := [1, 2, 3, 4]
  if args == ["probes"] then
    IO.println "catalog\treading\tretained\tadmit"
    for wire in catalogs do
      let r : Target := ⟨1, wire⟩
      let k : Target := ⟨1, wire + 10⟩
      let options (x : Target) :=
        [("exact", x), ("parent", {x with space := 0}), ("other", {x with wire := x.wire + 20})]
      for (reading, offered) in options r do
        for (retained, kept) in options k do
          IO.println (String.intercalate "\t" [toString wire, reading, retained,
            toString (probe [offered, kept] r k)])
    return
  let normal : Field := ⟨.observed, true, true, false, true⟩
  let roles : List (String × Field × Option Nat) :=
    [("absent", {normal with role := .absent}, none), ("public", normal, some 7),
     ("unmarked", {normal with mark := false}, some 7),
     ("excluded", {normal with input := false}, some 7),
     ("masked", {normal with masked := true}, none),
     ("fact", {normal with measurement := false}, none),
     ("retracted", {normal with masked := true}, some 7),
     ("reclassified", {normal with measurement := false}, some 7),
     ("secret", {normal with role := .secret}, some 7),
     ("config", {normal with role := .intent}, none),
     ("released", {normal with role := .absent}, some 7)]
  let access : List (String × Access) :=
    [("all", ⟨false, true, true⟩), ("space", ⟨false, true, true⟩),
     ("kind", ⟨false, true, true⟩), ("sibling", ⟨false, false, true⟩),
     ("parent", ⟨false, false, true⟩), ("writer", ⟨true, false, true⟩),
     ("delegated", ⟨false, true, true⟩), ("restricted", ⟨false, true, false⟩),
     ("limited-writer", ⟨true, false, false⟩), ("none", ⟨false, false, true⟩)]
  IO.println "catalog\trole\tgrant\tfound\tmark\tmeasure\tseries\tpoint\tselect"
  for wire in catalogs do
    for (role, field, sample) in roles do
      for (grant, a) in access do
        let v := observe field a sample
        IO.println (String.intercalate "\t" [toString wire, role, grant,
          toString v.found, toString v.mark, toString v.measurement,
          toString v.series, toString (v.point == some 7), toString v.selected])
