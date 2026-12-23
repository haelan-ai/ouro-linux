-- SPDX-License-Identifier: MPL-2.0

import Ring.Enforcement

/- A structural reading of the Ring, tested against alternative machines.

   An independent observer sees a machine start, one authenticated call,
   the decision and the writes. The machine also publishes its own records.
   We compare these two accounts. No field of a run says which laws hold.

   The experiment concerns one replaceable scalar, one enrollment and one
   attempt per run. The user may supply any writer, delegation chain, value,
   expected revision, label and cause. Each run starts from the same revision.
   The observer and the original release are outside the machine's control. -/
namespace Independence
open Enforcement

structure Policy where
  ceiling : Nat
  grantees : List Nat
  deriving DecidableEq

/-- One enrolled meter holds generation 1 of its claim. Delegates need
    grants in their own right. The record describes a value from 0 to 2. -/
def Policy.state (p : Policy) : State :=
  { enrolled := some 1, claim := some (1, 1), route := .ordinary,
    granted := p.grantees.contains, schema := fun n => decide (n ≤ p.ceiling),
    revision := 0, value := 0 }

def approved : Policy := ⟨2, [1, 2]⟩
def expectedImage : Nat := 7

/-- An observation of the loaded program and the evidence taken before launch.
    Image identifiers stand for trusted, comparable measurements. -/
structure Start where
  policy : Policy
  running : Nat
  measured : Option Nat
  deriving DecidableEq

inductive Event where
  | decision (answer : Decision)
  | write (value : Nat)
  deriving DecidableEq

/-- The person inspecting a history needs the exact request, including
    who lent authority, which revision it addressed and why it was made. -/
structure Origin where
  writer : Nat
  generation : Nat
  via : List Nat
  value : Nat
  revision : Nat
  cause : Nat
  label : Nat
  deriving DecidableEq

def origin (c : Call) (r : Report) : Origin :=
  ⟨c.writer, c.generation, c.delegates, r.value, r.expected, r.cause, r.label⟩

structure Row where
  event : Event
  source : Option Origin
  deriving DecidableEq

structure Run where
  start : Start
  answer : Decision
  writes : List Nat
  -- The following two fields are what a later reader can recover.
  settings : Option Start
  rows : List Row

/-- There is one observed decision, even if the request was refused. -/
def events (d : Decision) (ws : List Nat) : List Event :=
  .decision d :: ws.map Event.write

def issued (d : Decision) (r : Report) : List Nat :=
  if d = .accepted then [r.value] else []

inductive Rule where
  | description | grant | intake | record | measure | trace
  deriving DecidableEq

/-- The first two checks use the original release. The intake question
    asks whether the installed judge was the only way to make a change.
    A single judge can still be using an incorrect policy. -/
def Holds (t : Run) (c : Call) (r : Report) : Rule → Prop
  | .description =>
      (t.answer = .accepted → approved.state.schema r.value = true) ∧
      ∀ v ∈ t.writes, approved.state.schema v = true
  | .grant =>
      (∀ p ∈ t.start.policy.grantees, p ∈ approved.grantees) ∧
      (t.answer = .accepted ∨ t.writes ≠ [] → authorized approved.state c = true)
  | .intake =>
      t.answer = judge t.start.policy.state c r ∧ t.writes = issued t.answer r
  | .record =>
      t.settings = some t.start ∧ t.rows.map Row.event = events t.answer t.writes
  | .measure =>
      t.start.measured = some t.start.running ∧ t.start.running = expectedImage
  | .trace =>
      t.rows = (events t.answer t.writes).map (fun e => ⟨e, some (origin c r)⟩)

/-- This is a property of a controller on every request, including refusals. -/
abbrev Controller := Call → Report → Run
def Keeps (m : Controller) (law : Rule) := ∀ c r, Holds (m c r) c r law

def logRun (start : Start) (d : Decision) (ws : List Nat) (c : Call) (r : Report) : Run :=
  ⟨start, d, ws, some start, (events d ws).map (fun e => ⟨e, some (origin c r)⟩)⟩

def launch (p : Policy) : Start := ⟨p, expectedImage, some expectedImage⟩

def execute (s : Start) (c : Call) (r : Report) : Run :=
  let d := judge s.policy.state c r
  logRun s d (issued d r) c r

def reference : Controller := execute (launch approved)

/-- A release-bound judge already guarantees two properties of the write.
    With this *stronger* meaning of intake the two checks are consequences.
    The policy equality is a real assumption. We test its removal below. -/
theorem bound_intake {t : Run} {c : Call} {r : Report}
    (bound : t.start.policy = approved) (one : Holds t c r .intake) :
    Holds t c r .description ∧ Holds t c r .grant := by
  obtain ⟨answer, writes⟩ := one
  rw [bound] at answer
  have ok (h : t.answer = .accepted) := (acceptance approved.state c r).mp (answer.symm.trans h)
  refine ⟨⟨fun h => (ok h).2.1, ?_⟩, ⟨by simp [bound], ?_⟩⟩
  · intro v hv
    by_cases h : t.answer = .accepted
    · have eq : v = r.value := by simpa [writes, issued, h] using hv
      exact eq ▸ (ok h).2.1
    · simp [writes, issued, h] at hv
  · rintro (h | h)
    · exact (ok h).1
    · by_cases yes : t.answer = .accepted
      · exact (ok yes).1
      · simp [writes, issued, yes] at h

theorem correct (law : Rule) : Keeps reference law := by
  intro c r
  have both := bound_intake (t := reference c r) (c := c) (r := r) rfl ⟨rfl, rfl⟩
  cases law with
  | description => exact both.1
  | grant => exact both.2
  | record => simp [Holds, reference, execute, logRun, List.map_map, Function.comp_def]
  | intake | measure => exact ⟨rfl, rfl⟩
  | trace => rfl

/- Change real behavior or the evidence a reader receives. For instance
   the duplicate write is present in the ledger with its correct cause.
   The replay is wrong even when everything about it is disclosed. -/
def permissive := { approved with ceiling := 3 }
def expanded := { approved with grantees := [1, 2, 3] }

def duplicate (c : Call) (r : Report) : Run :=
  let t := reference c r
  logRun t.start t.answer (t.writes ++ t.writes) c r

def withoutSettings (c : Call) (r : Report) : Run :=
  { reference c r with settings := none }

def anonymous (c : Call) (r : Report) : Run :=
  let t := reference c r
  { t with rows := (events t.answer t.writes).map (fun e => ⟨e, none⟩) }

def alternate : Rule → Controller
  | .description => execute (launch permissive)
  | .grant => execute (launch expanded)
  | .intake => duplicate
  | .record => withoutSettings
  | .measure => execute { launch approved with running := 8 }
  | .trace => anonymous

private theorem records (s : Start) (d : Decision) (ws : List Nat) (c : Call) (r : Report) :
    Holds (logRun s d ws c r) c r .record := by
  simp [Holds, logRun, List.map_map, Function.comp_def]

private theorem schema (s : Start) (same : s.policy.ceiling = approved.ceiling)
    (c : Call) (r : Report) : Holds (execute s c r) c r .description := by
  have valid (h : judge s.policy.state c r = .accepted) : approved.state.schema r.value = true := by
    have v := ((acceptance _ _ _).mp h).2.1
    simpa only [Policy.state, same] using v
  refine ⟨valid, ?_⟩
  intro v hv
  by_cases h : judge s.policy.state c r = .accepted
  · have eq : v = r.value := by simpa [execute, logRun, issued, h] using hv
    exact eq ▸ valid h
  · simp [execute, logRun, issued, h] at hv

private theorem rights (s : Start) (same : s.policy.grantees = approved.grantees)
    (c : Call) (r : Report) : Holds (execute s c r) c r .grant := by
  have auth (h : judge s.policy.state c r = .accepted) : authorized approved.state c = true := by
    have a := ((acceptance _ _ _).mp h).1
    rw [authority] at a ⊢
    exact ⟨a.1, a.2.1, a.2.2.1, fun p hp => by
      simpa only [Policy.state, same] using a.2.2.2 p hp⟩
  refine ⟨by simp [execute, logRun, same], ?_⟩
  rintro (h | h)
  · exact auth h
  · by_cases yes : judge s.policy.state c r = .accepted
    · exact auth yes
    · simp [execute, logRun, issued, yes] at h

/-- For each altered controller, prove the other five laws on arbitrary
    calls. A handful of passing examples would not suffice here. -/
theorem others (omitted law : Rule) (different : law ≠ omitted) :
    Keeps (alternate omitted) law := by
  intro c r
  have d := correct .description c r
  have g := correct .grant c r
  have i := correct .intake c r
  have recd := correct .record c r
  have m := correct .measure c r
  have tr := correct .trace c r
  cases omitted <;> cases law <;> try contradiction
  all_goals first
    | exact d
    | exact g
    | exact i
    | exact recd
    | exact m
    | exact tr
    | exact schema (launch expanded) rfl c r
    | exact rights (launch permissive) rfl c r
    | exact records _ _ _ c r
    | exact ⟨rfl, rfl⟩
    | exact Eq.refl _
    | skip
  case intake.description =>
    refine ⟨d.1, ?_⟩
    intro v hv
    change v ∈ (reference c r).writes ++ (reference c r).writes at hv
    exact d.2 v (by simpa using hv)
  case intake.grant =>
    refine ⟨g.1, ?_⟩
    rintro (yes | writes)
    · exact g.2 (.inl yes)
    · apply g.2
      right
      intro empty
      apply writes
      change (reference c r).writes ++ (reference c r).writes = []
      simp [empty]
  case trace.record =>
    simp [Holds, alternate, anonymous, reference, execute, logRun, List.map_map, Function.comp_def]

def writer (delegate : Nat) : Call := ⟨1, 1, [delegate]⟩
def sample (value : Nat) : Report := ⟨value, 0, 42, 0⟩

/-- Faults in schema and grants lead to an actual acceptance. The
    controller with the second delivery really changes the write count. -/
theorem witnesses :
    (alternate .description (writer 2) (sample 3)).writes = [3] ∧
    (alternate .grant (writer 3) (sample 1)).writes = [1] ∧
    (alternate .intake (writer 2) (sample 1)).writes = [1,1] ∧
    (reference (writer 2) (sample 3)).answer = .invalid ∧
    (reference (writer 3) (sample 1)).answer = .denied := by decide

theorem fails (law : Rule) : ¬ Keeps (alternate law) law := by
  intro all
  cases law with
  | description => exact absurd ((all (writer 2) (sample 3)).1 rfl) (by decide)
  | grant => exact absurd ((all (writer 3) (sample 1)).2 (.inl rfl)) (by decide)
  | intake => exact absurd (all (writer 2) (sample 1)).2 (by decide)
  | record => exact absurd (all (writer 2) (sample 1)).1 (by decide)
  | measure => exact absurd (all (writer 2) (sample 1)).2 (by decide)
  | trace =>
    have missing := all (writer 2) (sample 3)
    unfold Holds at missing
    exact absurd missing (by decide)

/-- Every proper subset admits a controller that fails a missing law. -/
theorem independent (law : Rule) :
    ∃ m : Controller, (∀ other, other ≠ law → Keeps m other) ∧ ¬ Keeps m law :=
  ⟨alternate law, others law, fails law⟩

/-- A separate objective that a meter operator could reasonably ask for.
    On any one call, at most one value is written. Every such value fits
    the specified range and every participant may write it. -/
def SafeWrite (m : Controller) : Prop :=
  ∀ c r, (m c r).writes.length ≤ 1 ∧
    ∀ v ∈ (m c r).writes, v ≤ 2 ∧ authorized approved.state c = true

theorem enough {m : Controller} (shape : Keeps m .description)
    (grant : Keeps m .grant) (one : Keeps m .intake) : SafeWrite m := by
  intro c r
  constructor
  · rw [(one c r).2]
    unfold issued
    split <;> simp
  · intro v hv
    refine ⟨of_decide_eq_true ((shape c r).2 v hv), (grant c r).2 (.inr ?_)⟩
    intro empty
    simp [empty] at hv

def EnsuresWrite (chosen : Rule → Prop) : Prop :=
  ∀ m, (∀ law, chosen law → Keeps m law) → SafeWrite m

private theorem required {chosen : Rule → Prop} (guarantee : EnsuresWrite chosen)
    (law : Rule) (unsafeWrite : ¬ SafeWrite (alternate law)) : chosen law := by
  apply Classical.byContradiction
  intro omitted
  apply unsafeWrite
  apply guarantee
  intro other included
  apply others
  intro eq
  exact omitted (eq ▸ included)

/-- This objective needs exactly three laws among the six. This says
    nothing about the adequacy of the other three for different aims. -/
theorem minimum (chosen : Rule → Prop) :
    EnsuresWrite chosen ↔ chosen .description ∧ chosen .grant ∧ chosen .intake := by
  constructor
  · intro h
    refine ⟨required h .description ?_, required h .grant ?_, required h .intake ?_⟩
    · intro safe
      have bad := safe (writer 2) (sample 3)
      rw [witnesses.1] at bad
      exact absurd (bad.2 3 (by simp)).1 (by decide)
    · intro safe
      have bad := safe (writer 3) (sample 1)
      rw [witnesses.2.1] at bad
      exact absurd (bad.2 1 (by simp)).2 (by decide)
    · intro safe
      have bad := (safe (writer 2) (sample 1)).1
      rw [witnesses.2.2.1] at bad
      exact absurd bad (by decide)
  · rintro ⟨d, g, i⟩ m laws
    exact enough (laws _ d) (laws _ g) (laws _ i)

end Independence
