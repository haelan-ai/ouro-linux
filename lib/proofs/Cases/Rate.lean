-- SPDX-License-Identifier: MPL-2.0

import Foundation.Rate
open Rate

private def display (value : Option Nat) : String :=
  match value with
  | none => "-"
  | some n => toString n

def main : IO Unit := do
  IO.println "case\trate"
  let mut idx := 0
  for limit in [2000000000,5000000000] do
    for time in [0,1,500000000,1000000000,3000000000] do
      for elapsed in [1,1000000000,2000000000,4000000000] do
        for count in [0,1,2,7,2^64-1] do
          for final in [1,2,6,9,2^64-1] do
            for mid in [none, some 0, some 1] do
              let observations := [some (Point.mk 0 0 1 1 none), mid.map (fun s => Point.mk s time count 2 (some 1)),
                                    some (Point.mk 0 elapsed final 3 (some 2))]
              IO.println s!"{idx}\t{display (rate limit observations)}"
              idx := idx + 1
  -- A second read, a missed report, a new writer and a fresh equal report.
  let head := Point.mk 0 0 10 1 none
  for last in [Point.mk 0 1000000000 10 1 none, Point.mk 0 1000000000 15 3 (some 2),
               Point.mk 0 1000000000 15 2 none, Point.mk 0 1000000000 10 2 (some 1)] do
    IO.println s!"{idx}\t{display (rate 2000000000 [some head,some last])}"
    idx := idx + 1
