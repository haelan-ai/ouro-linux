-- SPDX-License-Identifier: MPL-2.0

/- Begin outside Ouro. An observer distinguishes situations. A person
   judges an act in its situation. Can someone who sees only the report
   always choose an act that meets that judgment? -/
namespace Purpose

variable {World Report Act : Type}

def Can (see : World → Report) (meets : World → Act → Prop) : Prop :=
  ∃ choose : Report → Act, ∀ w, meets w (choose (see w))

/-- A single act must work throughout each class of indistinguishable
    situations. As the policy is total, even unused inputs need a default. -/
theorem common (see : World → Report) (meets : World → Act → Prop) :
    Can see meets ↔ ∀ r, ∃ a, ∀ w, see w = r → meets w a := by
  constructor
  · rintro ⟨choose, ok⟩ r
    exact ⟨choose r, fun w e => e ▸ ok w⟩
  · intro h
    exact ⟨fun r => (h r).choose, fun w => (h (see w)).choose_spec w rfl⟩

/-- Compare reports by the distinctions they preserve, independent of
    encoding, size or how the observer obtained them. -/
def Refines {Other : Type} (fine : World → Report) (coarse : World → Other) : Prop :=
  ∀ x y, fine x = fine y → coarse x = coarse y

/-- For a question with one correct answer per situation there is a
    least informative sufficient report, up to the distinctions it makes. -/
theorem exactAnswer [Nonempty Act] (see : World → Report) (answer : World → Act) :
    Can see (fun w a => a = answer w) ↔ Refines see answer := by
  rw [common]
  constructor
  · intro h x y same
    obtain ⟨_, ok⟩ := h (see y)
    exact (ok x same).symm.trans (ok y rfl)
  · intro fine r
    by_cases reached : ∃ w, see w = r
    · obtain ⟨x, hx⟩ := reached
      exact ⟨answer x, fun y hy => fine x y (hx.trans hy.symm)⟩
    · exact ⟨Classical.choice (inferInstance : Nonempty Act), fun w hw => (reached ⟨w, hw⟩).elim⟩

inductive Side where
  | left | right
  deriving DecidableEq, Inhabited

/- If either of two actions can count as success, the least report
   need not exist. The middle case can be grouped with either end. -/
namespace Priority
open Side

-- A priority fixes which tray to water. No priority means either will do.
def meets (priority : Option Side) (valve : Side) : Prop :=
  priority = none ∨ priority = some valve

def mustLeft (p : Option Side) : Bool := decide (p = some left)
def mustRight (p : Option Side) : Bool := decide (p = some right)

theorem eitherReport : Can mustLeft meets ∧ Can mustRight meets := by
  constructor
  · refine ⟨fun b => if b then left else right, ?_⟩
    rintro (_ | (_ | _)) <;> unfold meets <;> decide
  · refine ⟨fun b => if b then right else left, ?_⟩
    rintro (_ | (_ | _)) <;> unfold meets <;> decide

theorem noCommonReduction (see : Option Side → Report)
    (l : Refines mustLeft see) (r : Refines mustRight see) : ¬ Can see meets := by
  have eq := (r (some left) none rfl).trans (l none (some right) rfl)
  rintro ⟨choose, ok⟩
  have hl := ok (some left)
  rw [eq] at hl
  have hr := ok (some right)
  simp [meets] at hl hr
  exact Side.noConfusion (hl.trans hr.symm)

end Priority

/- Now try a specific decomposition. List the possible destinations
   of a single dose. An empty list means no account of what can happen.
   A list containing none includes a real outcome with no delivery. -/
namespace Water
open Side

inductive Aim where
  | dry | only (tray : Side) | either
  deriving DecidableEq

structure Task where
  dry : Side
  outcomes : Side → List (Option Side)
  aim : Aim
  allowed : Side → Bool

def wants (t : Task) : Option Side → Bool
  | none => false
  | some tray => match t.aim with
    | .dry => decide (tray = t.dry)
    | .only target => decide (tray = target)
    | .either => true

def assured (t : Task) (a : Side) : Bool :=
  !(t.outcomes a).isEmpty && (t.outcomes a).all (wants t)

def usable (t : Task) (a : Side) : Bool := t.allowed a && assured t a

theorem specification (t : Task) (a : Side) :
    usable t a = true ↔ t.allowed a = true ∧ t.outcomes a ≠ [] ∧
      ∀ y ∈ t.outcomes a, wants t y = true := by
  simp [usable, assured, List.all_eq_true]

/-- A guarantee about the model transfers to an actual outcome only
    under an explicit coverage assumption. -/
theorem delivered {t : Task} {a : Side} {actual : Option Side}
    (ok : usable t a = true) (covered : actual ∈ t.outcomes a) :
    t.allowed a = true ∧ wants t actual = true := by
  obtain ⟨allowed, _, all⟩ := (specification t a).mp ok
  exact ⟨allowed, all _ covered⟩

-- A sound refusal to promise water still leaves the watering job undone.
def solves (t : Task) : Option Side → Prop
  | some a => usable t a = true
  | none => ∀ a, usable t a = false

inductive Question where
  | actual | possible | purpose | permitted

def straight (s : Side) := [some s]

-- Replace just the omitted answer with a fixed placeholder.
def without (q : Question) (t : Task) : Task :=
  match q with
  | .actual => { t with dry := left }
  | .possible => { t with outcomes := straight }
  | .purpose => { t with aim := .either }
  | .permitted => { t with allowed := fun _ => false }

def pair (q : Question) (needed : Side) : Task :=
  match q with
  | .actual => ⟨needed, straight, .dry, fun _ => true⟩
  | .possible =>
    ⟨left, fun a => [some (if a = needed then left else right)], .dry, fun _ => true⟩
  | .purpose => ⟨left, straight, .only needed, fun _ => true⟩
  | .permitted => ⟨left, straight, .either, fun a => decide (a = needed)⟩

theorem indistinguishable (q : Question) :
    without q (pair q left) = without q (pair q right) := by cases q <;> rfl

theorem forced (q : Question) (s a : Side) :
    usable (pair q s) a = true ↔ a = s := by
  cases q <;> cases s <;> cases a <;> decide

theorem onlyAnswer (q : Question) (s : Side) (answer : Option Side) :
    solves (pair q s) answer ↔ answer = some s := by
  cases answer with
  | some a => simp [solves, forced]
  | none =>
    have fits := (forced q s s).mpr rfl
    exact iff_of_false (fun h => absurd fits (by simp [h s])) (by simp)

/-- Every omission defeats *any* policy over the remaining answers,
    even though each witness has exactly one usable action. -/
theorem omission (q : Question) : ¬ Can (without q) solves := by
  rintro ⟨choose, ok⟩
  have must (s : Side) : choose (without q (pair q s)) = some s :=
    (onlyAnswer q s _).mp (ok _)
  have h := must left
  rw [indistinguishable, must right] at h
  contradiction

/-- The same decision can instead consume just two bits computed
    upstream. This loses the reasons why an action was excluded. -/
def options (t : Task) := (usable t left, usable t right)

def pick : Bool × Bool → Option Side
  | (true, _) => some left
  | (false, true) => some right
  | (false, false) => none

theorem picked (t : Task) : solves t (pick (options t)) := by
  unfold options
  cases l : usable t left <;> cases r : usable t right <;> simp [pick, solves, l, r]
  intro a
  cases a <;> assumption

theorem compressed : Can options solves := ⟨pick, picked⟩

theorem available (t : Task) : pick (options t) ≠ none ↔ ∃ a, usable t a = true := by
  have ok := picked t
  cases e : pick (options t) with
  | none =>
    rw [e] at ok
    change ∀ a, usable t a = false at ok
    simp [ok]
  | some a =>
    rw [e] at ok
    exact ⟨fun _ => ⟨a, ok⟩, fun _ => by simp⟩

def extend (t : Task) (extra : Side → Bool) : Task :=
  { t with allowed := fun a => t.allowed a || extra a }

/-- Hold the observations, predictions and aim fixed. New permission to
    operate a valve can never remove uncertainty about where water goes. -/
theorem changesChoice {t : Task} (hold : pick (options t) = none) (extra : Side → Bool) :
    pick (options (extend t extra)) ≠ none ↔ ∃ a, extra a = true ∧ assured t a = true := by
  rw [available]
  have stuck := picked t
  rw [hold] at stuck
  change ∀ a, usable t a = false at stuck
  constructor
  · rintro ⟨a, ha⟩
    change ((t.allowed a || extra a) && assured t a) = true at ha
    simp only [Bool.and_eq_true, Bool.or_eq_true] at ha
    obtain ⟨prior | new, works⟩ := ha
    · have old := stuck a
      simp [usable, prior, works] at old
    · exact ⟨a, new, works⟩
  · rintro ⟨a, new, works⟩
    refine ⟨a, ?_⟩
    change ((t.allowed a || extra a) && assured t a) = true
    simp [new, works]

/-- Each delivery in this model needs a single valve. If broadening
    authority helps, one of those grants would have sufficed by itself. -/
theorem oneEnough {t : Task} (hold : pick (options t) = none) (extra : Side → Bool)
    (helps : pick (options (extend t extra)) ≠ none) :
    ∃ a, extra a = true ∧ pick (options (extend t (fun b => decide (b = a)))) ≠ none := by
  obtain ⟨a, added, works⟩ := (changesChoice hold extra).mp helps
  exact ⟨a, added, (changesChoice hold _).mpr ⟨a, by simp, works⟩⟩

/-- Both tasks yield no usable valve. One needs a grant and the other
    has a known failure of delivery despite having every grant. -/
theorem cannotExplain : ¬ Can options (fun t allowed => allowed = t.allowed left) := by
  let denied : Task := ⟨left, straight, .dry, fun _ => false⟩
  let blocked : Task := ⟨left, fun _ => [none], .dry, fun _ => true⟩
  have same : options denied = options blocked := rfl
  intro h
  exact absurd ((exactAnswer _ _).mp h denied blocked same) (by decide)

end Water
end Purpose
