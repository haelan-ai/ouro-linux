-- SPDX-License-Identifier: MPL-2.0

import Foundation.Distinction

namespace Purpose.Distinction.DNS

open Discovery

-- Attempts 0 through 2 share all original inputs. Attempt 3 has no
-- outcome in this history. Candidate measurements describe the route
-- and network namespace selected before a lookup.
abbrev Log := Prediction.History Nat Bool
abbrev Read := Nat → Nat → Nat

def samples (route space : List Nat) : Read :=
  fun t f => (if f == 0 then route else space)[t]!

def fields (menu : Nat) := [1,0].filter (menu.testBit ·)

def mask (fs : List Nat) := fs.foldl (fun n f => n + 2^f) (0 : Nat)

-- Compare the new attempt to the old ones only where authorized.
-- If none can match, there is no reason to request another comparison
-- for this particular rule.
def next (read : Read) (h : Log) (fs : List Nat) (available : Nat) : String := Id.run do
  let known := fs.filter (available.testBit ·)
  if !h.any (fun e => key read known e.1 == key read known 3) then return "?"
  let missing := fs.filter fun f => !(available.testBit f)
  if !missing.isEmpty then return s!"ask{mask missing}"
  match forecast read h fs 3 with
  | none => return "?"
  | some true => return "Y"
  | some false => return "N"

def assess (read : Read) (h : Log) (past available : Nat) : String := Id.run do
  let menu := fields past
  let candidates := discover read h menu
  if candidates.isEmpty then return "-\t-"
  let rows := candidates.map fun fs => s!"{mask fs}={next read h fs available}"
  return s!"{String.intercalate "," rows}\t{next read h menu available}"

def prior : Log := [(0,true), (1,false), (2,true)]
def constant := [0,0,0,0]
def left := [0,1,0,0]
def right := [0,1,0,1]

-- Exactly the same initial problem. The name of the helpful instrument
-- changes between the two worlds, so the initial records cannot name it.
theorem noChoice :
    ¬∃ choose : Log → Nat,
      consistent (samples left constant) prior [choose prior] = true ∧
      consistent (samples constant left) prior [choose prior] = true := by
  rintro ⟨choose, h₁, h₂⟩
  by_cases route : choose prior = 0
  · rw [route] at h₂
    revert h₂
    decide
  · have bad := (pairs ..).mp h₁ (0,true) (by decide) (1,false) (by decide)
    exact Bool.false_ne_true (bad (by simp [key, samples, route, constant])).symm

theorem rivals :
    assess (samples left right) prior 3 0 = "1=ask1,2=ask2\task3" ∧
    assess (samples left right) prior 3 3 = "1=Y,2=N\t?" := by decide

-- The combined description retains both possibilities for the
-- previously unseen combination. Either verdict retires one shortcut.
theorem fourth :
    let read := samples left right
    discover read (prior ++ [(3,true)]) [1,0] = [[0]] ∧
    discover read (prior ++ [(3,false)]) [1,0] = [[1]] ∧
    consistent read (prior ++ [(3,true)]) [1,0] = true ∧
    consistent read (prior ++ [(3,false)]) [1,0] = true := by decide

-- A difference between attempts 0 and 1 is insufficient if the
-- same measurement groups attempts 1 and 2 together.
theorem bothNeeded :
    let read := samples [0,1,1,0] [0,0,1,0]
    assess read prior 1 1 = "-\t-" ∧
    assess read prior 2 2 = "-\t-" ∧
    assess read prior 3 1 = "3=ask2\task2" ∧
    assess read prior 3 3 = "3=Y\tY" := by decide

theorem noFurtherRequest :
    assess (samples [0,1,1,2] [0,0,1,0]) prior 3 1 = "3=?\t?" ∧
    assess (samples [0,1,2,3] constant) prior 1 1 = "1=?\t?" := by decide

-- An equality pattern gets a new number for each first occurrence.
-- Label 0 always denotes the first attempt's value within that column.
def patterns : Nat → List (List Nat)
  | 0 => [[]]
  | n+1 => (patterns n).flatMap fun xs =>
    (List.range (xs.eraseDups.length + 1)).map fun i => xs ++ [i]

theorem coverage : (patterns 4).length = 15 := by decide

def history (bits : Nat) : Log := (List.range 3).map fun i => (i, bits.testBit i)

def gaps (bits : Nat) :=
  let different (a b : Nat) := bits.testBit a != bits.testBit b
  (if different 0 1 then 1 else 0) +
  (if different 0 2 then 2 else 0) +
  (if different 1 2 then 4 else 0)

def code (xs : List Nat) := String.join (xs.map toString)

end Purpose.Distinction.DNS

open Purpose.Distinction.DNS

def main : IO Unit := do
  IO.println "reports\troute\tspace\tpast\tcurrent\tgaps\trules\tfull"
  for bits in [0:8] do
    let h := history bits
    let reports := String.join (h.map fun e => if e.2 then "Y" else "N")
    for r in patterns 4 do
      for s in patterns 4 do
        let read := samples r s
        for past in [0:4] do
          for current in [0:4] do
            IO.println s!"{reports}\t{code r}\t{code s}\t{past}\t{current}\t{gaps bits}\t{assess read h past current}"
