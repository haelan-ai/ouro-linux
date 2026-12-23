-- SPDX-License-Identifier: MPL-2.0

import Foundation.Prediction
import Cases.Network

namespace Purpose.Prediction.DNS
open Investigation.DNS

-- The two gateways are approved. Directed tests and application
-- lookups can be subject to different routing rules.
inductive Model where
  | local | upstream | east | split | blocked | both
  deriving DecidableEq

inductive Test where
  | probeA | probeB | appA | appB
  deriving DecidableEq

def models := [Model.local, .upstream, .east, .split, .blocked, .both]
def tests := [Test.probeA, .probeB, .appA, .appB]

def probe : Model → Nat
  | .east => 2
  | .both => 3
  | _ => 1

def application : Model → Network
  | .local | .upstream => ⟨1,3⟩
  | .east | .split => ⟨2,3⟩
  | .blocked => ⟨0,3⟩
  | .both => ⟨3,3⟩

def expected (m : Model) : Test → Bool
  | .probeA => (probe m).testBit 0
  | .probeB => (probe m).testBit 1
  | .appA => suitable (application m) false
  | .appB => suitable (application m) true

-- A timeout is possible under every model. An explicit negative
-- verdict is available only from the simulated instrument.
def accepts (m : Model) (t : Test) (r : Option Bool) :=
  r.all fun b => b == expected m t

abbrev Log := History Test (Option Bool)

def predicts (m : Model) (b : Bool) := suitable (application m) b

def recommends (live : List Model) (b : Bool) :=
  !live.isEmpty && live.all fun m => predicts m b

theorem recommendation (prior : List Model) (h : Log) (b : Bool) :
    recommends (remaining accepts prior h) b = true ↔
      Justified accepts prior h (fun m => predicts m b = true) := by
  simp [recommends, Justified]

-- A causal distinction is invisible even if we grant the entire menu.
def instruments : Experiment.Protocol Model Test (Option Bool) where
  authorized _ _ := True
  preserves _ _ := True
  responds m t r := accepts m t r = true

def localFault (m : Model) := decide (m = .local)

theorem sameTests :
    ¬∃ plan, Experiment.Wins instruments (fun m b => localFault m = b) .local plan ∧
      Experiment.Wins instruments (fun m b => localFault m = b) .upstream plan := by
  apply noDiagnosis instruments .local .upstream _ localFault (by decide)
  intro t _ _ r
  cases t <;> rfl

theorem sameRepair (h : Log) :
    fits accepts .local h = fits accepts .upstream h ∧
    recommends [.local,.upstream] false = true := by
  refine ⟨?_, rfl⟩
  apply (indistinguishable accepts (fun _ => True) .local .upstream).mp _ h (by simp)
  intro t _ r
  cases t <;> rfl

-- The initial menu excludes the real explanation. Its unique survivor
-- after the probe confidently sends the application the wrong way.
def initial := [Model.local, .east]
def expanded := initial ++ [.split, .blocked]
def first : Log := [(.probeA, some true)]
def surprise : Log := first ++ [(.appA, some false)]

theorem wrong :
    remaining accepts initial first = [.local] ∧
    recommends (remaining accepts initial first) false = true ∧
    fits accepts .split first = true ∧ predicts .split false = false := by decide

theorem revise :
    remaining accepts initial surprise = [] ∧
    remaining accepts expanded surprise = [.split,.blocked] ∧
    remaining accepts expanded (surprise ++ [(.appB,none)]) = [.split,.blocked] ∧
    remaining accepts expanded (surprise ++ [(.appB,some true)]) = [.split] ∧
    remaining accepts expanded (surprise ++ [(.appB,some false)]) = [.blocked] := by decide

theorem timeout (prior : List Model) (h : Log) (t : Test) :
    remaining accepts prior (h ++ [(t,none)]) = remaining accepts prior h := by
  rw [replay]
  simp [remaining, fits, accepts]

-- A report from one named test in one run. The last case means two
-- incompatible descriptions of the *same* outcome.
inductive Report where
  | untested | silence | yes | no | disputed
  deriving DecidableEq

def reports := [Report.untested, .silence, .yes, .no, .disputed]

def symbol : Report → String
  | .untested => "."
  | .silence => "?"
  | .yes => "Y"
  | .no => "N"
  | .disputed => "!"

def reading : Report → Option (Option Bool)
  | .untested | .disputed => none
  | .silence => some none
  | .yes => some (some true)
  | .no => some (some false)

def select (mask : Nat) := models.zipIdx.filterMap fun (m,i) =>
  if mask.testBit i then some m else none

def bits {α : Type} (menu : List α) (keep : α → Bool) :=
  menu.zipIdx.foldl (fun mask item =>
    if keep item.1 then mask + 2^item.2 else mask) (0 : Nat)

-- These are potential distinctions, not authorizations to run tests.
def useful (live : List Model) (t : Test) :=
  live.any (fun m => expected m t) && live.any (fun m => !(expected m t))

/-- Whichever conclusive reply arrives, at least one model will be
    contradicted and at least one will still fit. -/
theorem informative (live : List Model) (t : Test) :
    useful live t = true ↔ ∀ answer : Bool,
      (∃ m ∈ live, accepts m t (some answer) = true) ∧
      (∃ m ∈ live, accepts m t (some answer) = false) := by
  simp [useful, accepts, Bool.forall_bool, and_comm]

theorem freshTest :
    tests.filter (useful (remaining accepts expanded surprise)) = [.appB] := by decide

-- A conclusive answer which would contradict all survivors. Show
-- only tests for which no conclusive verdict has been received.
def refutes (live : List Model) (t : Test) (answer : Bool) :=
  !live.isEmpty && live.all fun m => !(accepts m t (some answer))

theorem refutesExactly (live : List Model) (t : Test) (answer : Bool) :
    refutes live t answer = true ↔ RefutesAll accepts live t (some answer) := by
  simp [refutes, RefutesAll]

def challenges (live : List Model) (rs : List Report) :=
  String.join ((tests.zip rs).map fun (t,r) =>
    if r != .untested && r != .silence then "."
    else if refutes live t true then "Y"
    else if refutes live t false then "N"
    else ".")

theorem challengeConsensus :
    let live := remaining accepts initial first
    tests.filter (useful live) = [] ∧
    challenges live [.yes,.untested,.untested,.untested] = ".YNY" := by decide

def summary (prior : List Model) (rs : List Report) : String := Id.run do
  if rs.contains .disputed then return "disputed\t-\t-\t-\t-"
  let log := (tests.zip rs).filterMap fun (t,r) => (reading r).map (t,·)
  let live := remaining accepts prior log
  if live.isEmpty then return "reopen\t0\t-\t-\t-"
  let survivors := bits models (live.contains ·)
  let repairs := bits [false,true] (recommends live)
  let next := bits tests (useful live)
  let decision := if repairs != 0 then "recommend" else
    if live.all (fun m => !(feasible (application m))) then "neither" else "open"
  return s!"{decision}\t{survivors}\t{repairs}\t{next}\t{challenges live rs}"

theorem conflict :
    summary initial [.disputed,.untested,.untested,.untested] = "disputed\t-\t-\t-\t-" ∧
    summary initial [.yes,.untested,.no,.untested] = "reopen\t0\t-\t-\t-" ∧
    summary expanded [.yes,.untested,.no,.untested] = "open\t24\t0\t8\t.Y.." := by decide

end Purpose.Prediction.DNS

open Purpose.Prediction.DNS

def main : IO Unit := do
  IO.println "reports\tprior\tdecision\tsurvivors\trepairs\ttests\tchallenges"
  for a in reports do
    for b in reports do
      for c in reports do
        for d in reports do
          let rs := [a,b,c,d]
          let label := String.join (rs.map symbol)
          for prior in [1:64] do
            IO.println s!"{label}\t{prior}\t{summary (select prior) rs}"
