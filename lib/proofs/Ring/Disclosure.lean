-- SPDX-License-Identifier: MPL-2.0

import Foundation.Systems

/- The caller can name any root and ask for any individual fact below it.
   A request to operate is a separate, internal grant check. -/
namespace Systems
open Foundation (Key)

def owner : Fact → Key
  | .entry k | .member k _ | .report k _ => k
  | .grant _ r => match r with
    | .see k | .inspect k | .link k _ | .operate k => k

def answer (w : World) (c : Chain) (root : Key) (f : Fact) : Bool :=
  let v := view w c
  v.contains f && reaches v root (owner f)

/-- For any root, the output is a subset of the directly authorized facts.
    This holds even when a newly visible link changes the set of paths. -/
theorem confined {w : World} {c : Chain} {root : Key} {f : Fact}
    (seen : answer w c root f = true) :
    f ∈ w ∧ disclose w c f = true ∧ Path (view w c) root (owner f) := by
  simp only [answer, Bool.and_eq_true, List.contains_iff_mem, disclosed, exactPaths] at seen
  exact ⟨seen.1.1, seen.1.2, seen.2⟩

/-- A reader who knows a key can try it directly. No path can make a
    hidden condition readable, even if the underlying report is true. -/
theorem reportNeedsGrant {w : World} {c : Chain} {root k : Key} {value : Bool}
    (seen : answer w c root (.report k value) = true) :
    ∀ p ∈ c, Fact.grant p (.inspect k) ∈ w := by
  have ok := (confined seen).2.1
  simp only [disclose, Bool.and_eq_true] at ok
  exact (eachGrant.mp ok.2).2

theorem sameAnswer {x y : World} {c : Chain} (same : Same c x y)
    (root : Key) (f : Fact) : answer x c root f = answer y c root f := by
  simp [answer, sameReach same, show ∀ g, g ∈ view x c ↔ g ∈ view y c from same]

/-- A reader can always ask for an authorized link at its own source.
    A browser that hid every answer would fail this property. -/
theorem discover (w : World) (c : Chain) (a b : Key) :
    answer w c a (.member a b) = true ↔ Fact.member a b ∈ view w c := by
  simp only [answer, Bool.and_eq_true, List.contains_iff_mem, owner, exactPaths]
  refine ⟨And.left, fun given => ⟨given, .one ?_⟩⟩
  simp [direct, (edge given).1]

/-- An exact boundary. Every possible answer stays the same if and only
    if no readable membership changes. The result is independent of order. -/
theorem exactDisclosure {x y : World} (change : Regroup x y) (c : Chain) :
    (∀ root f, answer x c root f = answer y c root f) ↔
    ∀ a b, disclose x c (.member a b) = true →
      (Fact.member a b ∈ x ↔ Fact.member a b ∈ y) := by
  constructor
  · intro eq a b ok
    have same : Fact.member a b ∈ view x c ↔ Fact.member a b ∈ view y c := by
      rw [← discover, ← discover, eq]
    simpa only [disclosed, ← samePolicy change, ok, and_true] using same
  · intro same
    exact sameAnswer ((regroup_iff change c).mpr same)

/-- Every finite dialogue may choose the next query from earlier replies.
    Stopping is a choice made from that same transcript. -/
abbrev Strategy := List Bool → Option (Key × Fact)

def dialogue (w : World) (c : Chain) (choose : Strategy) : Nat → List Bool → List Bool
  | 0, history => history
  | fuel + 1, history =>
    match choose history with
    | none => history
    | some (root, f) => dialogue w c choose fuel (history ++ [answer w c root f])

theorem privateDialogue {x y : World} {c : Chain} (same : Same c x y)
    (choose : Strategy) (fuel : Nat) (history : List Bool) :
    dialogue x c choose fuel history = dialogue y c choose fuel history := by
  induction fuel generalizing history with
  | zero => rfl
  | succ _ ih =>
    simp only [dialogue, sameAnswer same]
    split
    · rfl
    · exact ih _

/-- Both guarantees at once. Regrouping can change public relationships.
    It cannot change any grant. If every edited edge is inaccessible to
    this reader it cannot even change a dialogue about descendants. -/
theorem composition {x y : World} (change : Regroup x y) (c : Chain) :
    (∀ r, allows x c r = allows y c r) ∧
    ((∀ a b, disclose x c (.member a b) = true →
      (Fact.member a b ∈ x ↔ Fact.member a b ∈ y)) →
      ∀ choose fuel, dialogue x c choose fuel [] = dialogue y c choose fuel []) := by
  exact ⟨authority change c, fun same choose fuel =>
    privateDialogue ((regroup_iff change c).mpr same) choose fuel []⟩

/-- A route is a convenience for selecting a target. The result is
    deliberately internal. It is not a public oracle for grants. -/
def routed (w : World) (c : Chain) (root target : Key) : Bool :=
  reaches (view w c) root target && allows w c (.operate target)

theorem exactTarget {x y : World} (change : Regroup x y) (c : Chain) (root target : Key) :
    routed y c root target = true ↔
      Path (view y c) root target ∧ allows x c (.operate target) = true := by
  simp only [routed, Bool.and_eq_true, exactPaths, authority change]

/-- Even the internal route decision is unchanged by edits confined to
    hidden links, as long as the grant records are fixed. -/
theorem sameRoute {x y : World} {c : Chain} (change : Regroup x y) (same : Same c x y)
    (root target : Key) : routed x c root target = routed y c root target := by
  simp only [routed, sameReach same, authority change]

/-- Revocation takes effect even if a caller remembers the exact route. -/
theorem revoked (w : World) (c : Chain) (root target : Key) {p : Nat}
    (acting : p ∈ c) (missing : Fact.grant p (.operate target) ∉ w) :
    routed w c root target = false := by
  cases h : routed w c root target with
  | false => rfl
  | true => exact absurd ((eachGrant.mp (Bool.and_eq_true_iff.mp h).2).2 p acting) missing

namespace Garden
private def house : Key := (0, 1)
private def room : Key := (1, 1)
private def valve : Key := (2, 1)
private def before : World :=
  [.entry house, .entry room, .entry valve, .member house room, .grant 0 (.see house),
   .grant 0 (.see valve), .grant 0 (.link house room), .grant 0 (.link room valve),
   .grant 0 (.operate house)]
private def after := Fact.member room valve :: before

/-- Walking the raw graph before filtering destinations leaks a hidden
    connection between two records the reader already knows. -/
private def late (w : World) : Bool :=
  reaches w house valve && visible w [0] valve

/-- Inheriting an ancestor's grant gives a reader new power by editing
    a description alone. This is the deliberately incorrect alternative. -/
private def inherited (w : World) : Bool :=
  reaches w house valve && allows w [0] (.operate house)

theorem counterexamples :
    Regroup before after ∧ Same [0] before after ∧
    late before = false ∧ late after = true ∧
    inherited before = false ∧ inherited after = true ∧
    answer before [0] house (.entry valve) = false ∧
    answer after [0] house (.entry valve) = false ∧
    allows after [0] (.operate valve) = false := by
  have change : Regroup before after := edit [] before room valve
  have same : Same [0] before after := by
    intro f
    have eq : view before [0] = view after [0] := by decide
    rw [eq]
  exact ⟨change, same, by decide⟩

end Garden
end Systems
