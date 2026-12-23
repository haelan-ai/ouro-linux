-- SPDX-License-Identifier: MPL-2.0

import Engine.Lifecycle

/- A pull observer sees one address through its current grants. An empty
   reading and an undisclosed value have different representations. This
   model handles one scalar field. Disclosure.lean handles private links. -/
namespace Observation
open Lifecycle

structure Grants where
  see : Bool
  inspect : Bool
  track : Bool

structure Status where
  version : Nat
  deadline : Option Nat
  expired : Bool
  withdrawn : Bool
  pending : Nat
  deriving DecidableEq

structure Snapshot where
  visible : Bool := false
  field : Option Nat := none
  status : Option Status := none
  deriving DecidableEq

def project (g : Grants) (s : State) : Snapshot :=
  if g.see then
    { visible := live s
      field := if g.inspect && live s then s.value else none
      status := if g.track && s.value.isSome then
        some ⟨s.version, s.deadline, !s.withdrawn && !fresh s, s.withdrawn, s.holders.length⟩
        else none }
  else {}

/-- No notice, or one notice carrying the complete new projection. -/
def poll (before after : Snapshot) : Option Snapshot :=
  if before = after then none else some after

theorem silent (before after : Snapshot) :
    poll before after = none ↔ before = after := by simp [poll]

theorem reconstruct (before after : Snapshot) :
    (poll before after).getD before = after := by
  unfold poll
  split
  · rename_i same
    exact same
  · rfl

theorem newInformation (before after result : Snapshot) (h : poll before after = some result) :
    result = after := by
  unfold poll at h
  split at h
  · contradiction
  · exact (Option.some.inj h).symm

theorem invisible (g : Grants) (s : State) (no : g.see = false) :
    project g s = {} := by simp [project, no]

theorem noField (g : Grants) (s : State) (no : g.inspect = false) :
    (project g s).field = none := by
  unfold project
  split <;> simp [no]

theorem untracked (g : Grants) (s : State) (no : g.track = false) :
    (project g s).status = none := by
  unfold project
  split <;> simp [no]

/-- Changes in a hidden field, version, deadline or holder set cannot be
    observed through discovery alone when availability is unchanged. -/
theorem discoveryOnly (a b : State) (same : live a = live b) :
    poll (project ⟨true, false, false⟩ a) (project ⟨true, false, false⟩ b) = none := by
  simp [silent, project, same]

/-- A reader losing access sees the same notice as one who still has
    access but whose record has been removed. -/
theorem disappearance (before : Snapshot) (g : Grants) (hidden missing : State)
    (gone : missing.value = none) :
    poll before (project { g with see := false } hidden) = poll before (project g missing) := by
  cases g with
  | mk see inspect track => cases see <;> simp [project, live, gone]

def observe (g : Grants) (initial : Snapshot) : List State → List (Option Snapshot)
  | [] => []
  | s :: rest => poll initial (project g s) :: observe g (project g s) rest

/-- The entire stream at matching poll points depends only on what
    these grants disclose. This says nothing about polling time. -/
theorem noninterference (g : Grants) (initial : Snapshot) (xs ys : List State)
    (same : xs.map (project g) = ys.map (project g)) :
    observe g initial xs = observe g initial ys := by
  induction xs generalizing initial ys with
  | nil => simp at same; simp [same]
  | cons head tail ih =>
    cases ys with
    | nil => simp at same
    | cons first rest =>
      simp only [List.map_cons, List.cons.injEq] at same
      simp only [observe, same.1, ih (project g first) rest same.2]

end Observation
