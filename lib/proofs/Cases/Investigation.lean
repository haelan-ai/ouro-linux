-- SPDX-License-Identifier: MPL-2.0

import Cases.Network
import Client.Navigation

namespace Purpose.Investigation.DNS
open Systems
open Foundation (Key)
open Navigation (Link)

-- A route entry surviving and every destination keeping the same next
-- hop are different promises. Model one stable next hop per destination.
def resolver : Nat := 0x01010101

def inLab (ip : Nat) : Prop := ip / 2^24 = 1

theorem conflict {Hop : Type} (route : Nat → Hop) (lab : Hop) (answers : Hop → Prop)
    (blocked : ¬answers lab)
    (keep : ∀ ip, inLab ip → route ip = lab) : ¬answers (route resolver) := by
  have inside : inLab resolver := by unfold inLab resolver; decide
  rw [keep resolver inside]
  exact blocked

def overrideHost {Hop : Type} (old : Nat → Hop) (via : Hop) (ip : Nat) :=
  if ip = resolver then via else old ip

theorem exceptionWorks {Hop : Type} (old : Nat → Hop) (via : Hop)
    (answers : Hop → Prop) (tested : answers via) :
    answers (overrideHost old via resolver) ∧
    ∀ ip, ip ≠ resolver → overrideHost old via ip = old ip := by
  constructor
  · simpa [overrideHost]
  · intro ip other
    simp [overrideHost, other]

inductive Brief where
  | filed | ask | silent
  deriving DecidableEq

-- A recorded instruction can be read with the appropriate grants.
-- Asking is a separate authorized reply in the unrecorded case only.
def answer (mode : Brief) (n : Network) : Option Nat :=
  if mode = .ask then some n.accepts else none

private def symptom : Key := (0,1)
private def route : Key := (1,1)
private def probe : Key := (2,1)
private def brief : Key := (3,1)
private def exception : Key := (4,1)

private def rights : List Right :=
  [.link symptom route, .inspect route, .link route probe, .inspect probe,
   .link brief route, .inspect brief, .operate exception]

structure Access where
  followsProbe : Bool
  followsBrief : Bool
  readsProbe : Bool
  readsBrief : Bool
  writes : Bool

-- The instruction points *at* the route. It is found by an incoming
-- reference. The path report is reached by following an outgoing link.
def access (measured : Bool) (mode : Brief) (mask : Nat) : Access :=
  let posted := decide (mode = .filed)
  let entries := [symptom, route] ++ (if measured then [probe] else []) ++
    (if posted then [brief] else [])
  let w : World := entries.map Fact.entry ++
    entries.map (fun key => .grant 0 (.see key)) ++ [.grant 0 (.inspect symptom)] ++
    rights.zipIdx.filterMap fun (r,i) => if mask.testBit i then some (.grant 0 r) else none
  let links : List Link := [⟨symptom, 0, .reference 0, route⟩,
    ⟨route, 0, .reference 0, probe⟩, ⟨brief, 0, .reference 0, route⟩]
  let index := Navigation.index w [0] links
  let reachesRoute := !(Navigation.select index symptom .links).isEmpty
  let outgoing := (Navigation.select index route .links).any (·.target == probe)
  let incoming := (Navigation.select index route .references).any (·.source == brief)
  let p := disclose w [0] (.report probe true)
  let i := disclose w [0] (.report brief true)
  ⟨reachesRoute && outgoing && p, reachesRoute && incoming && i,
    p, i, allows w [0] (.operate exception)⟩

def linked (a : Access) := read a.followsProbe a.followsBrief
def known (a : Access) := read a.readsProbe a.readsBrief
def clarified (a : Access) (mode : Brief) (n : Network) := (known a n, answer mode n)

def opened (measured : Bool) (mode : Brief) (n : Network) :=
  (read measured (decide (mode = .filed)) n, answer mode n)

-- Drop the promise that the investigator knows which pair to consider.
-- Even if we promise that a repair exists, a policy for every such
-- network must distinguish both kinds of variation in this report format.
abbrev Repairable := { n : Network // feasible n = true }

theorem allFeasible (paths instructions : Bool) :
    Can (fun n : Repairable => read paths instructions n.val)
      (fun n b => suitable n.val b = true) ↔ paths = true ∧ instructions = true := by
  constructor
  · intro ok
    constructor
    · cases paths with
      | true => rfl
      | false =>
        apply False.elim
        refine indistinguishable
          (x := (⟨⟨1,3⟩, rfl⟩ : Repairable)) (y := (⟨⟨2,3⟩, rfl⟩ : Repairable)) ?_ ?_ ok
        · rfl
        · decide
    · cases instructions with
      | true => rfl
      | false =>
        apply False.elim
        refine indistinguishable
          (x := (⟨⟨3,1⟩, rfl⟩ : Repairable)) (y := (⟨⟨3,2⟩, rfl⟩ : Repairable)) ?_ ?_ ok
        · rfl
        · decide
  · rintro ⟨rfl, rfl⟩
    -- Prefer A when it works and is acceptable. Otherwise feasibility gives B.
    refine ⟨fun r => !(suitable ⟨r.1.getD 0, r.2.getD 0⟩ false), ?_⟩
    rintro ⟨n, ok⟩
    change suitable n (!suitable n false) = true
    unfold feasible at ok
    cases h : suitable n false <;> simp_all

-- The owner has no preference between paths. Both worlds start with
-- the same symptom, but only one gateway works in each.
theorem pathMatters :
    let x : Network := ⟨1,3⟩
    let y : Network := ⟨2,3⟩
    let enough := access true .filed 15
    let unlinked := access true .filed 11
    let unreadable := access true .filed 7
    possible x y (fun _ => ()) = false ∧
    possible x y (linked enough) = true ∧ enough.writes = false ∧
    possible x y (linked unlinked) = false ∧ possible x y (known unlinked) = true ∧
    possible x y (known unreadable) = false ∧
    possible x y (known (access true .filed 71)) = false ∧
    possible x y (opened false .filed) = false := by decide

-- Both gateways work. Only the owner can tell us which is acceptable.
theorem askOwner :
    let x : Network := ⟨3,1⟩
    let y : Network := ⟨3,2⟩
    let a := access true .ask 127
    possible x y (known a) = false ∧
    possible x y (clarified a .ask) = true ∧
    possible x y (opened true .silent) = false ∧
    possible x y (linked (access true .filed 49)) = true := by decide

-- Even a perfect inventory and both working gateways cannot satisfy a
-- requirement to send every address in the prefix through the lab.
theorem noException (choose : Network → Bool) :
    suitable ⟨3,0⟩ (choose ⟨3,0⟩) = false := by
  cases choose ⟨3,0⟩ <;> decide

theorem noQuestionNeeded :
    possible ⟨3,1⟩ ⟨1,3⟩ (fun _ => ()) = true := by decide

-- Classify the first sufficient source. The last two cases are
-- counterfactual diagnostics for the author of the exercise.
def diagnosis (each initial links direct reply full : Bool) : String :=
  if !each then "infeasible"
  else if initial then "ready"
  else if links then "navigate"
  else if direct then "locate"
  else if reply then "ask"
  else if full then "disclosure"
  else "missing"

def rows (mode : Brief) (label : String) (sensor : Bool) (mask : Nat) : IO Unit := do
  let a := access sensor mode mask
  for i in [:16] do
    let x : Network := ⟨i / 4, i % 4⟩
    for j in [i:16] do
      let y : Network := ⟨j / 4, j % 4⟩
      let fixed := possible x y (fun _ => ())
      let links := possible x y (linked a)
      let direct := possible x y (known a)
      let reply := possible x y (clarified a mode)
      let full := possible x y (opened sensor mode)
      let result := diagnosis (feasible x && feasible y) fixed links direct reply full
      let config := s!"{sensor}\t{label}\t{mask}\t{x.works}\t{x.accepts}\t{y.works}\t{y.accepts}"
      let seen := s!"{a.followsProbe}\t{a.followsBrief}\t{a.readsProbe}\t{a.readsBrief}"
      let choices := s!"{fixed}\t{links}\t{direct}\t{reply}\t{full}\t{a.writes}\t{reply && a.writes}"
      IO.println s!"{config}\t{seen}\t{choices}\t{result}"

end Purpose.Investigation.DNS

open Purpose.Investigation.DNS

def main : IO Unit := do
  IO.println ("sensor\towner\tgrants\tpaths1\tintent1\tpaths2\tintent2\t" ++
    "linkedPath\tlinkedIntent\treadPath\treadIntent\t" ++
    "initial\tlinks\tknown\treply\tfull\twrite\texecute\tresult")
  for sensor in [false,true] do
    for (mode, label) in [(Brief.filed,"filed"),(.ask,"ask"),(.silent,"silent")] do
      for mask in [:128] do
        rows mode label sensor mask
