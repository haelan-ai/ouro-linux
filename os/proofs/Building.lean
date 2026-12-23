-- SPDX-License-Identifier: MPL-2.0

/-! A system that builds itself without its parts knowing each other. -/

/-! ## Pieces 13 and 14: a system that builds itself without its parts
knowing each other

Generic: these work for any kind of fact `α`, not only our records. A
part sees facts and adds facts. It never names another part. -/

namespace Building

variable {α : Type}

/-- A part: given the facts it sees, the facts it adds. -/
abbrev Part (α : Type) := List α → List α

/-- Every fact in `S` is in `T`. -/
def Sub (S T : List α) : Prop := ∀ a ∈ S, a ∈ T

/-! ### Piece 13: a part sees only what it wants -/

/-- A part built from what it wants: it is only ever shown the facts
`wants` picks out. -/
def ofWants (wants : α → Bool) (g : List α → List α) : Part α :=
  fun S => g (S.filter wants)

/-- No part knows another: adding facts a part doesn't want, from
anywhere, never changes what it does. -/
theorem unwanted_changes_nothing (wants : α → Bool) (g : List α → List α)
    (S X : List α) (hx : ∀ a ∈ X, wants a = false) :
    ofWants wants g (S ++ X) = ofWants wants g S := by
  simp only [ofWants, List.filter_append]
  have : X.filter wants = [] := by
    rw [List.filter_eq_nil_iff]; intro a ha; simp [hx a ha]
  rw [this, List.append_nil]

/-! ### Piece 14: in any order, the same end -/

/-- Seeing more never makes the part add less. -/
def Monotone (f : Part α) : Prop := ∀ S T, Sub S T → Sub (f S) (f T)

/-- One turn of part `f`: keep everything, add what it adds. -/
def turn (f : Part α) (S : List α) : List α := S ++ f S

/-- Run the parts in the order a schedule names them (a part may come
up many times, in any order). -/
def runSchedule (schedule : List (Part α)) (S : List α) : List α :=
  schedule.foldl (fun S f => turn f S) S

/-- Nothing any part would add is missing. -/
def Settled (parts : List (Part α)) (S : List α) : Prop := ∀ f ∈ parts, Sub (f S) S

/-- What the parts can build from the start `S0`, with no order at all:
a fact is in the start, or some part adds it after seeing facts that
can themselves be built. -/
inductive Buildable (parts : List (Part α)) (S0 : List α) : α → Prop where
  | start {a : α} : a ∈ S0 → Buildable parts S0 a
  | made {f : Part α} {T : List α} {a : α} :
      f ∈ parts → (∀ b ∈ T, Buildable parts S0 b) → a ∈ f T → Buildable parts S0 a

/-- Whatever the order, the parts build nothing beyond what's buildable. -/
theorem run_only_builds_buildable {parts : List (Part α)} {S0 : List α} :
    ∀ (schedule : List (Part α)) (S : List α), (∀ f ∈ schedule, f ∈ parts) →
      (∀ a ∈ S, Buildable parts S0 a) → ∀ a ∈ runSchedule schedule S, Buildable parts S0 a := by
  intro schedule
  induction schedule with
  | nil => intro S _ hS; simpa [runSchedule] using hS
  | cons f rest ih =>
    intro S hin hS
    simp only [runSchedule, List.foldl_cons]
    apply ih
    · intro g hg; exact hin g (List.mem_cons_of_mem _ hg)
    · intro a ha
      simp only [turn, List.mem_append] at ha
      rcases ha with ha | ha
      · exact hS a ha
      · exact .made (hin f (List.mem_cons_self ..)) hS ha

/-- And once settled, everything buildable is there, if every part is
monotone. -/
theorem settled_has_everything {parts : List (Part α)} {S0 S : List α}
    (hmono : ∀ f ∈ parts, Monotone f) (hset : Settled parts S) (h0 : Sub S0 S) :
    ∀ a, Buildable parts S0 a → a ∈ S := by
  intro a hb
  induction hb with
  | start ha => exact h0 _ ha
  | @made f T a hf _ hfa ih =>
    have hT : Sub T S := fun b hb => ih b hb
    exact hset f hf a (hmono f hf T S hT a hfa)

theorem start_kept (schedule : List (Part α)) (S : List α) : Sub S (runSchedule schedule S) := by
  induction schedule generalizing S with
  | nil => intro a ha; simpa [runSchedule] using ha
  | cons f rest ih =>
    intro a ha
    simp only [runSchedule, List.foldl_cons]
    exact ih (turn f S) a (by simp [turn, ha])

/-- THE RESULT: parts that only add (monotone) and never name each other
end at the same facts, whatever order they run in, as long as the run
goes on until it is settled. Nobody coordinates. -/
theorem same_end_any_order {parts : List (Part α)} {S0 : List α}
    (hmono : ∀ f ∈ parts, Monotone f)
    (s1 s2 : List (Part α)) (h1 : ∀ f ∈ s1, f ∈ parts) (h2 : ∀ f ∈ s2, f ∈ parts)
    (hset1 : Settled parts (runSchedule s1 S0)) (hset2 : Settled parts (runSchedule s2 S0)) :
    ∀ a, a ∈ runSchedule s1 S0 ↔ a ∈ runSchedule s2 S0 := by
  have hS0 : ∀ a ∈ S0, Buildable parts S0 a := fun a ha => .start ha
  intro a
  constructor
  · intro ha
    exact settled_has_everything hmono hset2 (start_kept s2 S0) a
      (run_only_builds_buildable s1 S0 h1 hS0 a ha)
  · intro ha
    exact settled_has_everything hmono hset1 (start_kept s1 S0) a
      (run_only_builds_buildable s2 S0 h2 hS0 a ha)

/-- A part built from what it wants is monotone when what it does with
those facts is. -/
theorem ofWants_monotone (wants : α → Bool) (g : List α → List α)
    (hg : ∀ S T, Sub S T → Sub (g S) (g T)) : Monotone (ofWants wants g) := by
  intro S T hST
  apply hg
  intro a ha
  simp only [List.mem_filter] at ha ⊢
  exact ⟨hST a ha.1, ha.2⟩

/-- A part written as "when these two facts are both present, add this"
is always monotone: more facts only make more pairs. Our writer's
follow-up from piece 8 has this shape: when a removal record and a record
standing on what it removed are both present, add a removal of the
latter. It reacts to a removal RECORD, never to something missing. -/
def byPairs (h : α → α → Option α) : Part α :=
  fun S => S.flatMap fun a => S.filterMap fun b => h a b

theorem byPairs_monotone (h : α → α → Option α) : Monotone (byPairs h) := by
  intro S T hST c hc
  simp only [byPairs, List.mem_flatMap, List.mem_filterMap] at hc ⊢
  obtain ⟨a, ha, b, hb, hab⟩ := hc
  exact ⟨a, hST a ha, b, hST b hb, hab⟩

/-! ### Where it breaks: reacting to something missing -/

/-- Adds "go" only while it does NOT see "stop". Seeing more ("stop")
makes it add less: not monotone. -/
def goUnlessStop : Part String := fun S => if S.contains "stop" then [] else ["go"]
def addStop : Part String := fun _ => ["stop"]

def orderA : List String := runSchedule [goUnlessStop, addStop] []
def orderB : List String := runSchedule [addStop, goUnlessStop] []

#eval (orderA, orderB)

/-- Both orders settle, and they end in different places. -/
theorem missing_breaks_order :
    Settled [goUnlessStop, addStop] orderA ∧ Settled [goUnlessStop, addStop] orderB ∧
    "go" ∈ orderA ∧ "go" ∉ orderB := by
  refine ⟨?_, ?_, by decide, by decide⟩ <;>
  · intro f hf a ha
    simp only [List.mem_cons, List.not_mem_nil, or_false] at hf
    rcases hf with rfl | rfl <;> revert a <;> decide

end Building

