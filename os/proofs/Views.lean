-- SPDX-License-Identifier: MPL-2.0

/- Research on views. No dependencies on the OS, its grant syntax, or any
   evaluator. A target can be a concrete field, record, or operation. A
   question holds fixed the caller, grant, time and all other inputs. -/
namespace Views

variable {Target Entry Question Answer : Type}

/-- The only information carried about a target is its entry. Can any
    relation on entries give the original decision for every question? -/
def Sufficient (showAs : Target → Entry) (may : Question → Target → Prop) : Prop :=
  ∃ via : Question → Entry → Prop, ∀ q t, via q (showAs t) ↔ may q t

/-- An exact answer exists precisely when no merged pair needs different
    answers. Existence is logical. This supplies no executable policy. -/
theorem sufficient_iff (showAs : Target → Entry) (may : Question → Target → Prop) :
    Sufficient showAs may ↔
    ∀ a b, showAs a = showAs b → ∀ q, may q a ↔ may q b := by
  constructor
  · rintro ⟨via, agrees⟩ a b same q
    exact (agrees q a).symm.trans (same.symm ▸ agrees q b : via q (showAs a) ↔ may q b)
  · intro uniform
    refine ⟨fun q e => ∃ t, showAs t = e ∧ may q t, ?_⟩
    intro q t
    constructor
    · rintro ⟨s, eq, allowed⟩
      exact (uniform s t eq q).mp allowed
    · intro allowed
      exact ⟨t, rfl, allowed⟩

/-- If any future policy may distinguish targets, the entry must distinguish
    them too. A single yes/no question about one target suffices to show it. -/
theorem all_policies_iff (showAs : Target → Entry) :
    (∀ may : Unit → Target → Prop, Sufficient showAs may) ↔
    (∀ a b, showAs a = showAs b → a = b) := by
  constructor
  · intro all a b same
    let onlyA : Unit → Target → Prop := fun _ t => a = t
    exact ((sufficient_iff showAs onlyA).mp (all onlyA) a b same ()).mp rfl
  · intro unique may
    apply (sufficient_iff showAs may).mpr
    intro a b same q
    rw [unique a b same]

/-- If selecting an entry recovers the exact target, the original judge
    yields exactly the same answer, including a refusal or its reason.
    This applies to successful selections. None means no resolved target. -/
theorem same_answer (showAs : Target → Entry) (select : Entry → Option Target)
    (returns : ∀ t, select (showAs t) = some t)
    (judge : Question → Target → Answer) (q : Question) (t : Target) :
    (select (showAs t)).map (judge q) = some (judge q t) := by
  rw [returns]
  rfl

/-- Reordering the same entries by kind or facet is one nonempty family
    of examples. The entry carries the target, which can stay invisible. -/
theorem both_orders {Kind Facet : Type}
    (kind : Target → Kind) (facet : Target → Facet)
    (judge : Question → Target → Answer) (q : Question) (t : Target) :
    let byKind := fun x => (kind x, facet x, x)
    let byFacet := fun x => (facet x, kind x, x)
    let first := fun e : Kind × Facet × Target => some e.2.2
    let second := fun e : Facet × Kind × Target => some e.2.2
    (first (byKind t)).map (judge q) = some (judge q t) ∧
    (second (byFacet t)).map (judge q) = some (judge q t) := by
  intro byKind byFacet first second
  exact ⟨same_answer byKind first (fun _ => rfl) judge q t,
         same_answer byFacet second (fun _ => rfl) judge q t⟩

/-- A request and its reply share a kind. For one caller, execution is
    allowed only on the request. A single decision for the kind cannot work. -/
inductive Part where
  | request | reply
  deriving DecidableEq

theorem kind_alone_fails :
    ¬ Sufficient (fun _ : Part => ()) (fun _ : Unit => fun part => part = .request) := by
  intro possible
  have impossible := ((sufficient_iff _ _).mp possible .request .reply rfl ()).mp rfl
  cases impossible

/-- Permission equivalence alone misses a target swap. Each of two distinct
    records is readable by this hypothetical caller. -/
theorem permissions_can_miss_a_swap :
    ∃ (select : Bool → Bool) (readable : Bool → Prop),
      (∀ t, readable (select t) ↔ readable t) ∧
      (∀ t, readable t) ∧ (∀ t, select t ≠ t) := by
  refine ⟨Bool.not, fun _ => True, fun _ => Iff.rfl, fun _ => trivial, ?_⟩
  intro t
  cases t <;> decide

end Views

#print axioms Views.sufficient_iff
#print axioms Views.all_policies_iff
#print axioms Views.same_answer
#print axioms Views.both_orders
#print axioms Views.kind_alone_fails
#print axioms Views.permissions_can_miss_a_swap
