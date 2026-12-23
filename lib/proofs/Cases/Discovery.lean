-- SPDX-License-Identifier: MPL-2.0

import Foundation.Discovery

namespace Purpose.Discovery.DNS

-- Fix resolver, gateway and network conditions. Bit 0 selects the
-- application, bit 1 TCP and bit 2 the second name. The other values
-- are the probe, UDP and the first name.
def feature (test field : Nat) := test.testBit field

abbrev Log := Prediction.History Nat Bool

def fields := [2, 1, 0]
def learn (h : Log) := discover feature h fields

-- The first two runs differ in two respects. Neither reason for
-- the different answers has been supplied to the learner.
def first : Log := [(0, true), (3, false)]
def third : Log := first ++ [(1, true)]
def fourth : Log := third ++ [(2, true)]

theorem rivals :
    learn first = [[0], [1]] ∧
    forecast feature first [0] 1 = some false ∧
    forecast feature first [1] 1 = some true := by decide

-- A unique minimal rule makes a forecast which a richer rule
-- could contradict without changing any of the old answers.
theorem premature :
    learn third = [[1]] ∧
    forecast feature third [1] 2 = some false ∧
    forecast feature third fields 2 = none ∧
    consistent feature (third ++ [(2, false)]) fields = true ∧
    consistent feature fourth fields = true := by decide

theorem interaction :
    learn fourth = [[1, 0]] ∧
    forecast feature fourth [1, 0] 7 = some false ∧
    learn (fourth ++ [(7, false)]) = [[1, 0]] ∧
    learn (fourth ++ [(7, true)]) = [[2, 1, 0]] := by decide

-- An individually indispensable pair can compete with a shorter rule.
theorem differentSizes :
    learn [(0,true), (5,false), (6,false)] = [[1,0], [2]] := by decide

-- The harness has no license to create a new field when the
-- available descriptions cannot distinguish two different verdicts.
theorem cannotSplit :
    discover feature fourth [0] = [] ∧
    learn (fourth ++ [(3, true)]) = [] := by decide

def mask (fs : List Nat) := fs.foldl (fun n f => n + 2^f) (0 : Nat)

def symbol : Option Bool → String
  | none => "?"
  | some true => "Y"
  | some false => "N"

def predictions (h : Log) (fs : List Nat) :=
  String.join ((List.range 8).map fun x => symbol (forecast feature h fs x))

def row (h : Log) (menu : List Nat) : String := Id.run do
  let rules := discover feature h menu
  if rules.isEmpty then return "-\t-"
  let entries := rules.map fun fs => s!"{mask fs}={predictions h fs}"
  return s!"{String.intercalate "," entries}\t{predictions h menu}"

-- A dot means no conclusive observation. Only the other entries
-- are read by the learner. There is no label for an untried test.
def history (code : Nat) : Log := (List.range 8).filterMap fun x =>
  match (code / 3^x) % 3 with
  | 0 => none
  | 1 => some (x, true)
  | _ => some (x, false)

def label (code : Nat) :=
  String.join ((List.range 8).map fun x =>
    match (code / 3^x) % 3 with
    | 0 => "."
    | 1 => "Y"
    | _ => "N")

end Purpose.Discovery.DNS

open Purpose.Discovery.DNS

def main : IO Unit := do
  IO.println "reports\tmenu\trules\tfull"
  for code in [0:3^8] do
    let h := history code
    let reports := label code
    for menu in [0:8] do
      let selected := fields.filter (menu.testBit ·)
      IO.println s!"{reports}\t{menu}\t{row h selected}"
