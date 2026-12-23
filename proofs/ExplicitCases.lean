-- SPDX-License-Identifier: MPL-2.0

import Explicit

open Explicit

def main : IO Unit := do
  IO.println "catalog\tassignment\tjudge\trole\troute\tpermission\tclaim\tpublish\tread\treference\tact"
  for catalog in [0,1,2] do
    let key := 2 * catalog + 10
    for assignment in [0,1,2] do
      for judge in [false,true] do
        for role in [0,1,2] do
          let kind := if role == 0 then Role.observation else if role == 1 then .setting else .request
          for path in (if role == 2 then [0,1,2,3] else [0]) do
            let result := if path == 0 then none else if path == 3 then some key else some (key + 1)
            let writer := fun k =>
              if k == key then (if assignment == 0 then none else some assignment)
              else if k == key + 1 then some (if path == 2 then 2 else 1)
              else none
            for perm in [0,1,2,3] do
              let g : Grants := ⟨writer, judge, perm % 2 == 1, perm >= 2⟩
              let d := verdict g 1 ⟨key, kind, result⟩
              IO.println s!"{catalog}\t{assignment}\t{judge}\t{role}\t{path}\t{perm}\t{d.claim}\t{d.publish}\t{d.read}\t{d.reference}\t{d.act}"
