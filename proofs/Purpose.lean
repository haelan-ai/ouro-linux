-- SPDX-License-Identifier: MPL-2.0

import Composition

/- Both callers already have permission to request a reset. There is one
   unit left. Suppose both requests are waiting when a person assigns
   priority. We can now test an objective that the intake never sees.

   The objective concerns which request is admitted. A receipt cannot
   establish whether a physical device recovered. -/
namespace Purpose

open Composition Composition.Reset
open Succession.Example (revised floor start)

/-- Check the receipts from this batch, after the common setup. Keep
    the original proposal with each acceptance. Counting successes alone
    would make the two outcomes indistinguishable. -/
def served (batch : List Proposal) : List Proposal :=
  ((journal lib ready batch).filter Receipt.accepted).map fun e => ask e.question

/-- The batch is the actual suffix of the history covered by Six. -/
theorem same_history (batch : List Proposal) :
    journal lib start (setup ++ batch) =
      journal lib start setup ++ journal lib ready batch :=
  journal_append lib start setup batch

/-- Both requests are admissible when considered first. The second
    request cannot spend the same unit again, in either order. -/
private theorem last_unit :
    (receipt lib (SelfMaking.intake lib ready first) second).accepted = false ∧
    (receipt lib (SelfMaking.intake lib ready second) first).accepted = false := by
  set_option maxRecDepth 10000 in
  set_option maxHeartbeats 4000000 in
    decide +kernel

private theorem outcome (a b : Proposal) (yes : (receipt lib ready a).accepted = true)
    (no : (receipt lib (SelfMaking.intake lib ready a) b).accepted = false) :
    served [a, b] = [a] := by
  simp only [served, journal, List.filter_cons, yes, no, ↓reduceIte, Bool.false_eq_true,
    List.filter_nil, List.map_cons, List.map_nil]
  rfl

theorem orders :
    served [first, second] = [first] ∧ served [second, first] = [second] :=
  ⟨outcome first second both_can_go_first.1 last_unit.1,
   outcome second first both_can_go_first.2 last_unit.2⟩

private theorem distinct : first ≠ second := by
  intro eq
  have writers := congrArg Proposal.writer eq
  exact absurd writers (by decide)

/-- A service commitment fixed outside the admission machinery. -/
def Meets (priority : Proposal) (batch : List Proposal) : Prop :=
  priority ∈ served batch

/-- The same requests, release, grants, starting state and judge. All
    six guarantees hold from bootstrap in both cases. The priority
    request is refused in one order and admitted in the other. -/
theorem lawful_failure :
    Six revised floor start (setup ++ [first, second]) ∧
    Six revised floor start (setup ++ [second, first]) ∧
    ¬ Meets second [first, second] ∧ Meets second [second, first] := by
  refine ⟨all_inputs _, all_inputs _, ?_, ?_⟩
  · simp [Meets, orders.1, Ne.symm distinct]
  · simp [Meets, orders.2]

/-- A chooser sees the same two requests in two worlds. Only the
    unreported human priority differs. Whichever order it chooses, one
    of those worlds misses its objective. -/
theorem priority_matters (batch : List Proposal)
    (order : batch = [first, second] ∨ batch = [second, first]) :
    Six revised floor start (setup ++ batch) ∧
    ¬ (Meets first batch ∧ Meets second batch) := by
  refine ⟨all_inputs _, ?_⟩
  rcases order with rfl | rfl
  · exact fun h => lawful_failure.2.2.1 h.2
  · simp [Meets, orders.2, distinct]

/-- The first admission spent this exact grant. -/
private theorem spent_once : (paid.find 2).isSome = true ∧ left paid 2 = 0 := by
  set_option maxRecDepth 10000 in
  set_option maxHeartbeats 4000000 in
    decide +kernel

set_option maxRecDepth 10000 in
set_option maxHeartbeats 4000000 in
/-- Even waiting through arbitrary further decisions, including upgrades,
    cannot rescue the second request under the original grant. A different
    grant would be a new decision by the person supplying authority. -/
theorem no_later_retry (intervening : List Proposal) :
    Six revised floor start (setup ++ first :: (intervening ++ [second])) ∧
    (receipt lib (run lib paid intervening) second).accepted = false := by
  refine ⟨all_inputs _, ?_⟩
  obtain ⟨grant, found⟩ := Option.isSome_iff_exists.mp spent_once.1
  rw [(replay lib paid intervening).2]
  let extra := (journal lib paid intervening).map Receipt.result
  let here := paid ++ extra
  have blocked := exhausted (r := Whole.candidate here second) found spent_once.2
    extra revised floor (SelfMaking.inForce here) rfl rfl
  exact (congrArg (fun b => SelfMaking.core here (Whole.candidate here second) && b)
    blocked).trans (Bool.and_false _)

end Purpose
