-- SPDX-License-Identifier: MPL-2.0

/- A word at the prompt may name a local command or an installed program.
   The host gives us the completed parser's reserved names and an ordered
   list of eligible executables. These theorems concern the choice made
   before starting a child. They assume the child honors the depth it
   receives. They make no claim about what that program does. -/
namespace Dispatch

structure Request where
  name : String
  args : List String
  completing : Bool
  framed : Bool
  index : Option Nat
  depth : Nat

structure Candidate where
  name : String
  path : String

structure Child where
  path : String
  args : List String
  depth : Nat
  index : Option Nat

/-- A completion frame starts with the separator and the CLI name.
    When no word follows the command, the local parser completes it. -/
def allowed (reserved : String → Bool) (q : Request) : Bool :=
  decide (q.depth < 2) && !(reserved q.name) && !(q.name.startsWith "-") &&
    (!q.completing || (q.framed && !q.args.isEmpty))

def first (name : String) : List Candidate → Option Candidate
  | [] => none
  | p :: rest => if p.name = name then some p else first name rest

/-- The index is the environment override sent to a completion provider.
    A single executable replaces two words in that provider's input. -/
def forward (q : Request) (p : Candidate) : Child :=
  if q.completing then
    ⟨p.path, "--" :: p.path :: q.args, q.depth + 1, q.index.map (· - 1)⟩
  else
    ⟨p.path, q.args, q.depth + 1, none⟩

def route (reserved : String → Bool) (q : Request) (programs : List Candidate) : Option Child :=
  if allowed reserved q then (first q.name programs).map (forward q) else none

variable (reserved : String → Bool) (q : Request) (programs : List Candidate)

theorem builtInsStayLocal (h : reserved q.name = true) :
    route reserved q programs = none := by
  simp [route, allowed, h]

theorem flagsStayLocal (h : q.name.startsWith "-" = true) :
    route reserved q programs = none := by
  simp [route, allowed, h]

theorem depthLimit (h : 2 ≤ q.depth) :
    route reserved q programs = none := by
  simp [route, allowed, Nat.not_lt.mpr h]

theorem completeNameLocally (mode : q.completing = true)
    (incomplete : q.framed = false ∨ q.args = []) :
    route reserved q programs = none := by
  rcases incomplete with h | h <;> simp [route, allowed, mode, h]

/-- Later installations with the same name cannot change this choice. -/
theorem firstMatch (name : String) (p : Candidate) (later : List Candidate)
    (found : p.name = name) (earlier : List Candidate)
    (miss : ∀ c ∈ earlier, c.name ≠ name) :
    first name (earlier ++ (p :: later)) = some p := by
  induction earlier with
  | nil => simp [first, found]
  | cons c cs ih =>
    have skip : c.name ≠ name := miss c (by simp)
    have rest : ∀ other ∈ cs, other.name ≠ name :=
      fun other member => miss other (List.mem_cons_of_mem c member)
    simp [first, skip, ih rest]

/-- Every eligible first match is forwarded, and every child came from
    that choice. The host still needs to start the executable. -/
theorem exactRoute (out : Child) :
    route reserved q programs = some out ↔
      allowed reserved q = true ∧
      ∃ p, first q.name programs = some p ∧ forward q p = out := by
  unfold route
  split
  · rename_i h
    cases first q.name programs <;> simp [h]
  · rename_i h
    simp [h]

theorem argumentsPreserved (out : Child) (sent : route reserved q programs = some out)
    (mode : q.completing = false) :
    out.args = q.args ∧ out.depth = q.depth + 1 ∧ out.index = none := by
  obtain ⟨_, p, _, rfl⟩ := (exactRoute reserved q programs out).mp sent
  simp [forward, mode]

theorem completionForwarded (out : Child) (sent : route reserved q programs = some out)
    (mode : q.completing = true) :
    out.args = "--" :: out.path :: q.args ∧ out.depth = q.depth + 1 ∧
    out.index = q.index.map (· - 1) := by
  obtain ⟨_, p, _, rfl⟩ := (exactRoute reserved q programs out).mp sent
  simp [forward, mode]

end Dispatch
