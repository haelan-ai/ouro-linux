-- SPDX-License-Identifier: MPL-2.0

import Ring.Disclosure

/- Bootstrap starts from a trusted, closed graph of descriptions. It gives
   its steward the exact reading of these descriptions. Here a report
   represents a record's scalar fields. No right to operate is issued. -/
namespace Bootstrap
open Foundation (Key)
open Systems

def reading (p : Nat) : Fact → Option Fact
  | .entry k => some (.grant p (.see k))
  | .member a b => some (.grant p (.link a b))
  | .report k _ => some (.grant p (.inspect k))
  | .grant .. => none

def boot (p : Nat) (data : World) : World :=
  data ++ data.filterMap (reading p)

structure Closed (data : World) : Prop where
  plain : ∀ p r, Fact.grant p r ∉ data
  endpoints : ∀ a b, Fact.member a b ∈ data → Fact.entry a ∈ data ∧ Fact.entry b ∈ data
  subjects : ∀ k b, Fact.report k b ∈ data → Fact.entry k ∈ data

variable {data : World} {p q : Nat} {k : Key}

private theorem original {f : Fact} (h : f ∈ data) :
    f ∈ boot p data := List.mem_append_left _ h

private theorem given {f : Fact} {r : Right} (h : f ∈ data)
    (e : reading p f = some (.grant p r)) :
    allows (boot p data) [p] r = true := by
  apply eachGrant.mpr
  refine ⟨by simp, ?_⟩
  intro x hx
  obtain rfl : x = p := by simpa using hx
  exact List.mem_append_right _ (List.mem_filterMap.mpr ⟨f, h, e⟩)

private theorem seen (h : Fact.entry k ∈ data) : visible (boot p data) [p] k = true :=
  Bool.and_eq_true_iff.mpr ⟨List.contains_iff_mem.mpr (original h), given h rfl⟩

/-- The standard projection returns precisely the release data to the steward. -/
theorem faithful (closed : Closed data) (p : Nat) (f : Fact) :
    f ∈ view (boot p data) [p] ↔ f ∈ data := by
  rw [disclosed]
  constructor
  · rintro ⟨present, ok⟩
    rcases List.mem_append.mp present with old | added
    · exact old
    obtain ⟨g, _, e⟩ := List.mem_filterMap.mp added
    cases g <;> simp [reading] at e
    all_goals subst f; contradiction
  · intro h
    refine ⟨original h, ?_⟩
    cases f with
    | entry k => exact seen h
    | report k b =>
      exact Bool.and_eq_true_iff.mpr ⟨seen (closed.subjects k b h), given h rfl⟩
    | member a b =>
      obtain ⟨left, right⟩ := closed.endpoints a b h
      exact Bool.and_eq_true_iff.mpr ⟨Bool.and_eq_true_iff.mpr ⟨seen left, seen right⟩, given h rfl⟩
    | grant who r => exact False.elim (closed.plain who r h)

/-- Applies to the Engine's own description at arbitrary nesting depth,
    including a path from its language to the schema of a schema. -/
theorem selfDescription (closed : Closed data) (p : Nat) {root : Key} {f : Fact}
    (existsInRelease : f ∈ data) (path : Path data root (owner f)) :
    answer (boot p data) [p] root f = true := by
  unfold answer
  exact Bool.and_eq_true_iff.mpr
    ⟨List.contains_iff_mem.mpr ((faithful closed p f).mpr existsInRelease),
      exactPaths.mpr (path.transfer fun g => (faithful closed p g).symm)⟩

theorem noControl (closed : Closed data) (p : Nat) (c : Chain) (k : Key) :
    allows (boot p data) c (.operate k) = false := by
  cases c with
  | nil => rfl
  | cons who rest =>
    have missing : Fact.grant who (.operate k) ∉ boot p data := by
      intro h
      rcases List.mem_append.mp h with old | added
      · exact closed.plain _ _ old
      obtain ⟨g, _, e⟩ := List.mem_filterMap.mp added
      cases g <;> simp [reading] at e
    simp [allows, missing]

theorem privateByDefault (closed : Closed data) (other : q ≠ p) (f : Fact) :
    f ∉ view (boot p data) [q] := by
  have missing (r : Right) : Fact.grant q r ∉ boot p data := by
    intro h
    rcases List.mem_append.mp h with old | added
    · exact closed.plain _ _ old
    obtain ⟨g, _, e⟩ := List.mem_filterMap.mp added
    cases g <;> simp [reading, Ne.symm other] at e
  rw [disclosed]
  cases f <;> simp [disclose, visible, allows, missing]

end Bootstrap
