-- SPDX-License-Identifier: MPL-2.0

/- A reading identifies one field at one revision in one Engine.
   The Ring supplies the visible fields, references, live revisions and
   validity intervals. A reader supplies a bearing for each citation.
   No assumption connects a writer's report to the physical world. -/
namespace Evidence

inductive Form where
  | observation | assertion | hypothesis
  deriving DecidableEq

structure Statement where
  engine : Nat
  address : Nat
  revision : Nat
  field : Nat
  form : Form
  deriving DecidableEq

structure Citation where
  claim : Statement
  source : Statement
  supports : Bool

structure View where
  engine : Nat
  now : Nat
  revision : Nat → Nat
  -- Disclosure includes tracking, the field's meaning and its value.
  visible : Statement → Bool
  -- The first tick at which the record is stale, if it can expire.
  expires : Nat → Option Nat
  references : Nat → Nat → Bool

def current (v : View) (s : Statement) : Bool :=
  decide (s.engine = v.engine) && decide (s.revision = v.revision s.address) &&
  v.visible s && (v.expires s.address).all (fun t => decide (v.now < t))

def eligible (v : View) (c : Citation) : Bool :=
  decide (c.claim.form ≠ .observation) && decide (c.source.form = .observation) &&
  current v c.claim && current v c.source && v.references c.claim.address c.source.address

def issue (v : View) (c : Citation) : Option Citation :=
  if eligible v c then some c else none

theorem issued (v : View) (c : Citation) :
    issue v c = some c ↔ c.claim.form ≠ .observation ∧ c.source.form = .observation ∧
      current v c.claim = true ∧ current v c.source = true ∧
      v.references c.claim.address c.source.address = true := by
  simp [issue, eligible, and_assoc]

-- Recheck every submitted citation. Even a reader holding a previous
-- citation needs the current view of both sides and the relationship.
def has (v : View) (target : Statement) (cs : List Citation) (side : Bool) : Bool :=
  cs.any fun c => decide (c.claim = target) && eligible v c && decide (c.supports = side)

inductive Assessment where
  | unresolved | supported | challenged | conflicting
  deriving DecidableEq

def assess (v : View) (target : Statement) (cs : List Citation) : Assessment :=
  match has v target cs true, has v target cs false with
  | false, false => .unresolved
  | true, false => .supported
  | false, true => .challenged
  | true, true => .conflicting

theorem witnessed (v : View) (s : Statement) (cs : List Citation) (b : Bool) :
    has v s cs b = true ↔ ∃ c ∈ cs, c.claim = s ∧ eligible v c = true ∧ c.supports = b := by
  simp [has, and_assoc]

theorem needsObservation {v : View} {s : Statement} {cs : List Citation} {b : Bool}
    (found : has v s cs b = true) :
    ∃ c ∈ cs, c.claim = s ∧ c.source.form = .observation ∧ current v c.source = true ∧
      current v s = true ∧ v.references s.address c.source.address = true := by
  obtain ⟨c, hc, rfl, ok, _⟩ := (witnessed ..).mp found
  simp [eligible, and_assoc] at ok
  exact ⟨c, hc, rfl, ok.2.1, ok.2.2.2.1, ok.2.2.1, ok.2.2.2.2⟩

theorem oldOrHidden {v : View} {s : Statement} (blocked : current v s = false)
    (cs : List Citation) : assess v s cs = .unresolved := by
  have absent (b : Bool) : has v s cs b = false := by
    cases h : has v s cs b with
    | false => rfl
    | true =>
      obtain ⟨_, _, _, _, _, live, _⟩ := needsObservation h
      simp [blocked] at live
  simp [assess, absent]

-- Different lists with the same usable citations give the same answer.
-- This covers reordering, repetition and adding invisible references.
theorem sameEvidence {v w : View} {xs ys : List Citation}
    (same : ∀ c, (c ∈ xs ∧ eligible v c = true) ↔ (c ∈ ys ∧ eligible w c = true))
    (s : Statement) : assess v s xs = assess w s ys := by
  have eq (b : Bool) : has v s xs b = has w s ys b := by
    apply Bool.eq_iff_iff.mpr
    rw [witnessed, witnessed]
    constructor
    · rintro ⟨c, hx, target, valid, side⟩
      obtain ⟨hy, valid'⟩ := (same c).mp ⟨hx, valid⟩
      exact ⟨c, hy, target, valid', side⟩
    · rintro ⟨c, hy, target, valid, side⟩
      obtain ⟨hx, valid'⟩ := (same c).mpr ⟨hy, valid⟩
      exact ⟨c, hx, target, valid', side⟩
  simp [assess, eq]

theorem earlier {v : View} {t : Nat} (advance : v.now ≤ t) {s : Statement}
    (live : current { v with now := t } s = true) : current v s = true := by
  cases h : v.expires s.address with
  | none => simpa [current, h] using live
  | some expiry =>
    simp [current, h] at live ⊢
    exact ⟨live.1, Nat.lt_of_le_of_lt advance live.2⟩

-- Expiration can remove one side of a conflict. It cannot supply a
-- previously missing witness on either side.
theorem timeCannotSupplyEvidence {v : View} {t : Nat} (advance : v.now ≤ t)
    {s : Statement} {cs : List Citation} {b : Bool}
    (later : has { v with now := t } s cs b = true) : has v s cs b = true := by
  obtain ⟨c, hc, target, ok, side⟩ := (witnessed ..).mp later
  simp [eligible, and_assoc] at ok
  refine (witnessed ..).mpr ⟨c, hc, target, ?_, side⟩
  simp [eligible, and_assoc]
  exact ⟨ok.1, ok.2.1, earlier advance ok.2.2.1, earlier advance ok.2.2.2.1, ok.2.2.2.2⟩

-- One report, two possible explanations. A dry tray could arise with a
-- blocked pipe or with water evaporating faster than it arrives.
structure Garden where
  blocked : Bool
  evaporating : Bool

def dry (g : Garden) := g.blocked || g.evaporating

theorem noDiagnosisFromDryness (diagnose : Bool → Bool) :
    ∃ g : Garden, diagnose (dry g) ≠ g.blocked := by
  cases h : diagnose true with
  | false => exact ⟨⟨true, false⟩, by simp [dry, h]⟩
  | true => exact ⟨⟨false, true⟩, by simp [dry, h]⟩

end Evidence
