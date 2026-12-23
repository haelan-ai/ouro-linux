-- SPDX-License-Identifier: MPL-2.0

import Cases.Network
import Foundation.Experiment
import Foundation.Systems
import Engine.Mutation

namespace Purpose.Experiment.Routes
open Investigation.DNS
open Foundation (Key)
open Systems (World Fact Right allows disclose)

-- The trial can select a private route or replace the shared one.
-- Count sends separately. An outside edit is a decision by another writer.
structure State where
  shared : Nat := 0
  scratch : Nat := 0
  sent : Nat := 0

inductive Event where
  | select (route : Nat)
  | outside (route : Nat)
  | send

def step (privateRoute : Bool) (s : State) : Event → State
  | .select n => if privateRoute then {s with scratch := n} else {s with shared := n}
  | .outside n => {s with shared := n}
  | .send => {s with sent := s.sent + 1}

def without (shared : Nat) : Event → Nat
  | .outside n => n
  | _ => shared

-- A shared edit fails this obligation at the first cut, regardless of
-- whether a later compensating edit would succeed.
theorem isolated (privateRoute : Bool) :
    (∀ s events, (List.foldl (step privateRoute) s events).shared =
      List.foldl without s.shared events) ↔ privateRoute = true := by
  constructor
  · intro ok
    cases privateRoute with
    | true => rfl
    | false => exact absurd (ok {} [.select 1]) (by decide)
  · rintro rfl
    apply Isolation.anyPrefix _ State.shared
    intro s e
    cases e <;> rfl

theorem sent (s : State) :
    let result := [.select 1, .send, .select s.scratch].foldl (step true) s
    result.shared = s.shared ∧ result.scratch = s.scratch ∧ result.sent ≠ s.sent :=
  ⟨rfl, rfl, Nat.succ_ne_self _⟩

-- The repair writer has superseded the trial. An undo bound to the
-- trial's revision must leave the later writer's record intact.
theorem staleUndo (s : Mutation.State) (v : Nat) (different : s.version ≠ v) :
    Mutation.step s (.edit v) = s := by
  apply Mutation.refusal
  simp [Mutation.candidate, Mutation.matchesVersion, different]

inductive Trial where
  | isolated | different | shared
  deriving DecidableEq

inductive Test where
  | current
  | probe (via : Bool)
  | trial (via : Bool)
  deriving DecidableEq

def tests : List Test := [.current, .probe false, .probe true, .trial false, .trial true]

theorem listed (t : Test) : t ∈ tests := by
  cases t with
  | current => decide
  | probe b | trial b => cases b <;> decide

private def paths : Key := (0,1)
private def instruction : Key := (1,1)
private def probeA : Key := (2,1)
private def probeB : Key := (2,2)
private def result : Key := (3,1)
private def route : Key := (4,1)

structure Setup where
  world : World
  matched : Bool
  trial : Trial
  loss : Bool

def setup (mask : Nat) (matched : Bool) (trial : Trial) (loss : Bool) : Setup :=
  let rights : List Right := [.inspect paths, .inspect instruction, .operate probeA,
    .operate probeB, .inspect result, .operate route]
  let visible := [paths, instruction, result]
  let world := visible.map Fact.entry ++ visible.map (fun k => .grant 0 (.see k)) ++
    rights.zipIdx.filterMap fun (r,i) => if mask.testBit i then some (.grant 0 r) else none
  ⟨world, matched, trial, loss⟩

def observe (s : Setup) := read (disclose s.world [0] (.report paths true))
  (disclose s.world [0] (.report instruction true))

def permitted (s : Setup) : Test → Bool
  | .current => true
  | .probe b => allows s.world [0] (.operate (if b then probeB else probeA))
  | .trial _ => allows s.world [0] (.operate route)

def preserves (s : Setup) : Test → Bool
  | .trial _ => s.trial != .shared
  | _ => true

-- The current path is broken on every machine. A mismatched test can
-- return either verdict. In the lossy model even a working route can
-- yield silence, and only a positive response is conclusive.
def outcomes (s : Setup) (n : Network) (t : Test) : List (Option Bool) :=
  let values := match t with
    | .current => [false]
    | .probe b => if s.matched then [n.works.testBit b.toNat] else [false,true]
    | .trial b => if s.trial = Trial.different then [false,true] else [n.works.testBit b.toNat]
  if !disclose s.world [0] (.report result true) then [none]
  else if s.loss then if values.contains true then [none, some true] else [none]
  else values.map some

def protocol (s : Setup) : Protocol Network Test (Option Bool) where
  authorized _ t := permitted s t = true
  preserves _ t := preserves s t = true
  responds n t r := r ∈ outcomes s n t

theorem responds (s : Setup) (n : Network) (t : Test) : ∃ r, r ∈ outcomes s n t := by
  cases t <;> simp only [outcomes] <;> (repeat' split) <;> simp

def distinguishes (s : Setup) (x y : Network) (t : Test) : Bool :=
  permitted s t && !(outcomes s x t).any (fun r => (outcomes s y t).contains r)

theorem separates (s : Setup) (x y : Network) (t : Test) :
    (preserves s t && distinguishes s x y t) = true ↔ Separates (protocol s) x y t := by
  simp [Separates, Ready, protocol, responds, distinguishes, and_comm, and_left_comm, and_assoc]

def guaranteed (s : Setup) (x y : Network) :=
  decide (observe s x ≠ observe s y) ||
    tests.any fun t => preserves s t && distinguishes s x y t

-- The table's Boolean test covers all terminating adaptive plans under
-- the stated assumptions, even plans longer than the list of tests.
theorem plans (s : Setup) (x y : Network)
    (hx : feasible x = true) (hy : feasible y = true)
    (apart : ∀ b, suitable x b = true → ¬suitable y b = true) :
    guaranteed s x y = true ↔
      ∃ plan : (Option Nat × Option Nat) → Plan Test (Option Bool) Bool,
        Wins (protocol s) (fun n b => suitable n b = true) x (plan (observe s x)) ∧
        Wins (protocol s) (fun n b => suitable n b = true) y (plan (observe s y)) := by
  have feasibleAct (n : Network) (h : feasible n = true) : ∃ b, suitable n b = true := by
    rcases Bool.or_eq_true_iff.mp h with yes | yes
    · exact ⟨false, yes⟩
    · exact ⟨true, yes⟩
  rw [criterion _ _ _ _ _ (feasibleAct x hx) (feasibleAct y hy) apart]
  simp only [guaranteed, Bool.or_eq_true, decide_eq_true_eq, List.any_eq_true, listed,
    true_and, separates]

-- Either a working A or a working B. A witnessed answer can settle
-- the choice even though every test can still return silence.
def west : Network := ⟨1,3⟩
def east : Network := ⟨2,3⟩
def lost := setup 60 true .isolated true

theorem positive :
    Supports (protocol lost) (fun n b => suitable n b = true)
      (fun n => n = west ∨ n = east) (.probe false) (some true) false := by
  refine ⟨⟨west, Or.inl rfl, by simp only [protocol]; decide⟩, ?_⟩
  rintro n (rfl | rfl) <;> simp only [protocol] <;> decide

theorem examples :
    guaranteed lost west east = false ∧
    guaranteed (setup 28 true .isolated false) west east = true ∧
    guaranteed (setup 12 true .isolated false) west east = false ∧
    guaranteed (setup 28 false .isolated false) west east = false ∧
    guaranteed (setup 60 false .isolated false) west east = true ∧
    guaranteed (setup 48 false .isolated false) west east = true ∧
    guaranteed (setup 48 false .different false) west east = false ∧
    guaranteed (setup 48 false .shared false) west east = false ∧
    distinguishes (setup 48 false .shared false) west east (.trial false) = true ∧
    guaranteed (setup 60 true .isolated false) ⟨3,1⟩ ⟨3,2⟩ = false := by decide

-- Now remove both hints. The investigator gets no pair and no promise
-- that either path works. "Neither" is a claim. "Open" withholds one.
inductive Verdict where
  | via (b : Bool)
  | neither
  | unresolved

def correct (n : Network) : Verdict → Prop
  | .via b => suitable n b = true
  | .neither => feasible n = false
  | .unresolved => False

def ideal := setup 30 true .isolated false

abbrev Search := Plan Test (Option Bool) Verdict

def consider (allowed : Nat) (b : Bool) (rest : Search) : Search :=
  if allowed.testBit b.toNat then
    .run (.probe b) fun
      | some true => .conclude (.via b)
      | some false => rest
      | none => .conclude .unresolved
  else rest

def search (intent : Option Nat) : Search :=
  match intent with
  | some allowed => consider allowed false (consider allowed true (.conclude .neither))
  | none => .conclude .unresolved

theorem candidate (n : Network) (b : Bool) (rest : Search) :
    Wins (protocol ideal) correct n (consider n.accepts b rest) ↔
      suitable n b = true ∨ Wins (protocol ideal) correct n rest := by
  have ready : Ready (protocol ideal) n (.probe b) := by
    refine ⟨?_, by rfl, responds _ _ _⟩
    change permitted ideal (.probe b) = true
    cases b <;> decide
  have reply (r) : (protocol ideal).responds n (.probe b) r ↔
      r = some (n.works.testBit b.toNat) := by
    change r ∈ [some (n.works.testBit b.toNat)] ↔ _
    simp
  cases h : n.accepts.testBit b.toNat <;> cases k : n.works.testBit b.toNat <;>
    simp [consider, h, Wins, ready, reply, k, correct, suitable]

theorem allNetworks (n : Network) :
    Wins (protocol ideal) correct n (search (observe ideal n).2) := by
  have visible : (observe ideal n).2 = some n.accepts := rfl
  rw [visible, search, candidate, candidate, Wins, correct]
  unfold feasible
  cases suitable n false <;> cases suitable n true <;> decide

-- Even choosing the first probe from the instruction cannot suffice.
-- The untested alternative can be the only repair or fail as well.
theorem oneProbe (pick : Nat → Bool) :
    ¬Can (fun n : Network => (n.accepts, n.works.testBit (pick n.accepts).toNat)) correct := by
  let other : Network := if pick 3 then west else east
  refine Investigation.indistinguishable (x := other) (y := ⟨0,3⟩) ?_ ?_
  · cases h : pick 3 <;> simp [other, east, west, h] <;> decide
  · rintro (b | _ | _)
    · cases b <;> cases h : pick 3 <;> simp only [other, h, correct] <;> decide
    · cases h : pick 3 <;> simp only [other, h, correct] <;> decide
    · simp [correct]

-- This is the rollback promise used by the decision procedure. It
-- protects the shared route at every stopping point, including failure.
theorem trialPreserves (s : Setup) (b : Bool) :
    preserves s (.trial b) = true ↔
    ∀ start events, (List.foldl (step (s.trial != .shared)) start events).shared =
      List.foldl without start.shared events := (isolated _).symm

def code : Option Bool → String
  | none => "?"
  | some false => "N"
  | some true => "Y"

def responses (s : Setup) (x y : Network) (t : Test) : String :=
  let report := fun n => String.join ((outcomes s n t).map code)
  if permitted s t then report x ++ "/" ++ report y else "denied"

def name : Test → String
  | .current => "current"
  | .probe false => "probe-a"
  | .probe true => "probe-b"
  | .trial false => "trial-a"
  | .trial true => "trial-b"

def rows (mask : Nat) (matched : Bool) (trial : Trial) (label : String) (loss : Bool) : IO Unit := do
  let s := setup mask matched trial loss
  let config := s!"{mask}\t{matched}\t{label}\t{loss}"
  for i in [:16] do
    let x : Network := ⟨i / 4, i % 4⟩
    for j in [i+1:16] do
      let y : Network := ⟨j / 4, j % 4⟩
      if feasible x && feasible y && !possible x y (fun _ => ()) then
        let pair := s!"{x.works}\t{x.accepts}\t{y.works}\t{y.accepts}"
        let passive := decide (observe s x ≠ observe s y)
        let replies := String.intercalate "\t" (tests.map (responses s x y))
        let first := if passive then "observe" else
          ((tests.find? fun t => preserves s t && distinguishes s x y t).map name).getD "open"
        let protectedRoute := preserves s (.trial false)
        IO.println s!"{config}\t{pair}\t{passive}\t{replies}\t{protectedRoute}\t{guaranteed s x y}\t{first}"

end Purpose.Experiment.Routes

open Purpose.Experiment.Routes

def main : IO Unit := do
  IO.println ("grants\tmatched\ttrial\tloss\tpaths1\tintent1\tpaths2\tintent2\t" ++
    "passive\tcurrent\tprobeA\tprobeB\ttrialA\ttrialB\tprotected\tguaranteed\tfirst")
  for mask in [:64] do
    for matched in [false, true] do
      for (trial, label) in [(Trial.isolated,"isolated"),(.different,"different"),(.shared,"shared")] do
        for loss in [false, true] do
          rows mask matched trial label loss
