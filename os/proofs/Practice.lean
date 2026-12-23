-- SPDX-License-Identifier: MPL-2.0

/- An address includes the full type and ID. A value represents the
   complete normalized setting. Editors propose a finite map, represented
   here by its lookup function. None in the outer option leaves an address
   alone. Some none removes it. -/
namespace Practice

abbrev Config := Nat → Option Nat
abbrev Edit := Nat → Option (Option Nat)

def project (base : Config) (edit : Edit) : Config :=
  fun k => (edit k).getD (base k)

structure Solution where
  accepts : Nat → Option (Option Nat) → Prop
  protect : Nat → Prop

def Matches (s : Solution) (edit : Edit) : Prop :=
  (∀ k, s.accepts k (edit k)) ∧ (∀ k, s.protect k → edit k = none)

-- The client compares the entire edit before asking for a signature.
-- No preservation proof depends on the particular setting or the author.
theorem preserved {s : Solution} {edit : Edit} (base : Config)
    (matchEdit : Matches s edit) {k : Nat} (guarded : s.protect k) :
    project base edit k = base k := by
  simp [project, matchEdit.2 k guarded]

theorem extraChange {s : Solution} {edit : Edit} {k : Nat}
    (unlisted : ∀ value, ¬s.accepts k (some value)) {v : Option Nat}
    (writes : edit k = some v) : ¬Matches s edit := by
  intro h
  exact unlisted v (writes ▸ h.1 k)

-- A cited check is identified by both its type and normalized arguments.
-- Even a real observation made with a different input cannot witness it.
structure Check where
  kind : Nat
  input : Nat

def Supported (required : Check) (cited : List Check) : Prop :=
  ∃ observation ∈ cited, observation.kind = required.kind ∧
    observation.input = required.input

theorem noOtherTarget {required : Check} {cited : List Check}
    (different : ∀ observation ∈ cited, observation.kind = required.kind →
      observation.input ≠ required.input) :
    ¬Supported required cited := by
  rintro ⟨observation, member, sameKind, sameInput⟩
  exact different observation member sameKind sameInput

-- A result observed before admission, or under a different configuration,
-- cannot establish recovery. Indices are positions on one validated
-- history chain. No amount of wall-clock time advances these positions.
structure Run where
  anchor : Nat
  asked : Nat
  proposal : Nat
  accepted : Nat
  basedOn : Nat
  marked : Nat
  applied : Config
  observed : Config
  holds : Prop

def Recovered (base : Config) (solution : Solution) (edit : Edit) (r : Run) : Prop :=
  Matches solution edit ∧ r.anchor < r.asked ∧ r.asked < r.accepted ∧
  r.basedOn = r.proposal ∧ r.accepted < r.marked ∧
  r.applied = project base edit ∧ r.observed = r.applied ∧ r.holds

variable {base : Config} {s : Solution} {edit : Edit} {r : Run}

theorem noPriorMark (old : r.marked ≤ r.accepted) : ¬Recovered base s edit r :=
  fun h => Nat.not_lt.mpr old h.2.2.2.2.1

theorem noOtherProposal (other : r.basedOn ≠ r.proposal) : ¬Recovered base s edit r :=
  fun h => other h.2.2.2.1

theorem recoveredPreserves (ok : Recovered base s edit r)
    {k : Nat} (guarded : s.protect k) : r.observed k = base k := by
  obtain ⟨matched, _, _, _, _, applied, observed, _⟩ := ok
  rw [observed, applied, preserved base matched guarded]

-- The author can mark a *complete* allowed alternative as correcting the
-- fault or working around it. A matching label is local evidence of intent.
-- No inference about a cause follows from an observed condition alone.
inductive Outcome where
  | correction
  | workaround

def Applied (base : Config) (s : Solution) (edit : Edit) (r : Run) : Prop :=
  Matches s edit ∧ r.anchor < r.asked ∧ r.asked < r.accepted ∧
  r.basedOn = r.proposal ∧ r.applied = project base edit ∧ r.observed = r.applied

-- Labels of all complete alternatives matching this edit, including any
-- wildcard matches. A disagreement cannot be resolved by ordering them.
def Corrected (base : Config) (s : Solution) (edit : Edit) (r : Run)
    (labels : List Outcome) : Prop :=
  Applied base s edit r ∧ .correction ∈ labels ∧ .workaround ∉ labels

theorem correctionRequiresApplication {labels : List Outcome}
    (ok : Corrected base s edit r labels) :
    r.basedOn = r.proposal ∧ r.observed = project base edit := by
  obtain ⟨⟨_, _, _, same, applied, observed⟩, _⟩ := ok
  exact ⟨same, observed.trans applied⟩

theorem correctedPreserves {labels : List Outcome}
    (ok : Corrected base s edit r labels) {k : Nat} (guarded : s.protect k) :
    r.observed k = base k := by
  rw [(correctionRequiresApplication ok).2, preserved base ok.1.1 guarded]

theorem noWorkaroundCredit {labels : List Outcome} (w : .workaround ∈ labels) :
    ¬Corrected base s edit r labels :=
  fun h => h.2.2 w

theorem unlabelled : ¬Corrected base s edit r [] := by
  intro h
  exact List.not_mem_nil h.2.1

-- Each rule tests the whole normalized edit. An exact document comparison
-- and a goal with many possible solutions use the same label selection.
-- The parser rejects a mixture of labeled and unlabeled alternatives.
structure Rule where
  accepts : Edit → Bool
  outcome : Option Outcome

def labelsFor (rules : List Rule) (edit : Edit) : List Outcome :=
  rules.filterMap fun rule => if rule.accepts edit then rule.outcome else none

theorem matchingLabel {rules : List Rule} {label : Outcome} :
    label ∈ labelsFor rules edit ↔
      ∃ rule ∈ rules, rule.accepts edit = true ∧ rule.outcome = some label := by
  simp only [labelsFor, List.mem_filterMap]
  apply exists_congr
  intro rule
  cases h : rule.accepts edit <;> simp

-- A rejected alternative cannot grant credit or veto it. Every matching
-- workaround blocks credit, regardless of its position in the file.
theorem ruleCredit {rules : List Rule} :
    Corrected base s edit r (labelsFor rules edit) ↔
      Applied base s edit r ∧
      (∃ rule ∈ rules, rule.accepts edit = true ∧ rule.outcome = some .correction) ∧
      ¬(∃ rule ∈ rules, rule.accepts edit = true ∧ rule.outcome = some .workaround) := by
  simp only [Corrected, matchingLabel]

theorem singleRuleCredit (accepts : Edit → Bool) (label : Option Outcome) :
    Corrected base s edit r (labelsFor [⟨accepts, label⟩] edit) ↔
      Applied base s edit r ∧ accepts edit = true ∧ label = some .correction := by
  rw [ruleCredit]
  simp only [List.mem_singleton, exists_eq_left]
  constructor
  · exact fun h => ⟨h.1, h.2.1⟩
  · rintro ⟨applied, accepted, rfl⟩
    exact ⟨applied, ⟨accepted, rfl⟩, fun h => by cases h.2⟩

theorem sameCreditForMatchingRules {left right : Edit → Bool}
    (agree : left edit = right edit) (label : Option Outcome) :
    Corrected base s edit r (labelsFor [⟨left, label⟩] edit) ↔
    Corrected base s edit r (labelsFor [⟨right, label⟩] edit) := by
  rw [singleRuleCredit, singleRuleCredit, agree]

theorem recoveredWorkaround (ok : Recovered base s edit r) :
    Recovered base s edit r ∧ ¬Corrected base s edit r [.workaround] :=
  ⟨ok, noWorkaroundCredit (by simp)⟩

theorem correctionBeforeRecovery (applied : Applied base s edit r) (unhealthy : ¬r.holds) :
    Corrected base s edit r [.correction] ∧ ¬Recovered base s edit r := by
  refine ⟨⟨applied, by simp, by simp⟩, ?_⟩
  rintro ⟨_, _, _, _, _, _, _, holds⟩
  exact unhealthy holds

-- Both combinations have witnesses, using the same initial setting and
-- the same allowed scope. The mark alone cannot settle the service check.
theorem distinctGrades :
    ∃ (b : Config) (scope : Solution) (fix bypass : Edit) (up down : Run),
      Recovered b scope bypass up ∧ ¬Corrected b scope bypass up [.workaround] ∧
      Corrected b scope fix down [.correction] ∧ ¬Recovered b scope fix down := by
  let b : Config := fun k => if k = 0 then some 1 else none
  let scope : Solution := ⟨fun k e => k < 2 ∨ e = none, fun k => k ≥ 2⟩
  let fix : Edit := fun k => if k = 0 then some (some 2) else none
  let bypass : Edit := fun k => if k = 1 then some (some 3) else none
  let run (e : Edit) (healthy : Prop) : Run :=
    ⟨0, 1, 2, 3, 2, 4, project b e, project b e, healthy⟩
  refine ⟨b, scope, fix, bypass, run bypass True, run fix False, ?_, ?_, ?_⟩
  · refine ⟨?_, by decide, by decide, rfl, by decide, rfl, rfl, trivial⟩
    constructor
    · intro k
      by_cases h : k = 1
      · subst k; exact Or.inl (by decide)
      · exact Or.inr (ite_eq_right h)
    · intro k hk
      change k ≥ 2 at hk
      exact ite_eq_right (by omega)
  · exact noWorkaroundCredit (by simp)
  · apply correctionBeforeRecovery _ (by simp [run])
    refine ⟨?_, by decide, by decide, rfl, rfl, rfl⟩
    constructor
    · intro k
      by_cases h : k = 0
      · subst k; exact Or.inl (by decide)
      · exact Or.inr (ite_eq_right h)
    · intro k hk
      change k ≥ 2 at hk
      exact ite_eq_right (by omega)

-- A return to health can coincide with deleting an intentional setting.
theorem healthyButWrong :
    ∃ (before : Config) (fix : Edit) (solution : Solution),
      project before fix 0 = some 1 ∧ before 1 = some 1 ∧
      project before fix 1 = none ∧ solution.protect 1 ∧ ¬Matches solution fix := by
  refine ⟨fun _ => some 1, fun k => if k = 1 then some none else none,
          ⟨fun _ _ => True, fun k => k = 1⟩, rfl, rfl, rfl, rfl, ?_⟩
  intro h
  have contradiction := h.2 1 rfl
  simp at contradiction

-- For one destination Path reports a winner from the matching entries.
-- Adding one route only needs that maximum. Removing a winner would
-- require knowing what was behind it.
namespace Routing

structure Route where
  width : Nat
  hop : Nat

def Best (routes : List Route) (chosen : Route) : Prop :=
  chosen ∈ routes ∧ ∀ entry ∈ routes, entry.width ≤ chosen.width

variable {routes : List Route} {old added : Route}

theorem moreSpecific (selected : Best routes old) (longer : old.width < added.width) :
    Best (added :: routes) added ∧
    ∀ other, Best (added :: routes) other → other = added := by
  constructor
  · refine ⟨by simp, ?_⟩
    intro entry member
    rcases List.mem_cons.mp member with rfl | prior
    · exact Nat.le_refl _
    · exact Nat.le_trans (selected.2 entry prior) (Nat.le_of_lt longer)
  · intro other best
    rcases List.mem_cons.mp best.1 with same | prior
    · exact same
    · exact False.elim (Nat.not_le_of_gt longer
        (Nat.le_trans (best.2 added (by simp)) (selected.2 other prior)))

theorem lessSpecific (selected : Best routes old) (shorter : added.width < old.width) :
    Best (added :: routes) old ∧ ¬ Best (added :: routes) added := by
  constructor
  · refine ⟨List.mem_cons_of_mem _ selected.1, ?_⟩
    intro entry member
    rcases List.mem_cons.mp member with rfl | prior
    · exact Nat.le_of_lt shorter
    · exact selected.2 entry prior
  · intro best
    exact Nat.not_le_of_gt shorter (best.2 old (List.mem_cons_of_mem _ selected.1))

theorem tied (selected : Best routes old) (same : added.width = old.width) :
    Best (added :: routes) old ∧ Best (added :: routes) added := by
  have all : ∀ entry ∈ added :: routes, entry.width ≤ old.width := by
    intro entry member
    rcases List.mem_cons.mp member with rfl | prior
    · exact Nat.le_of_eq same
    · exact selected.2 entry prior
  exact ⟨⟨List.mem_cons_of_mem _ selected.1, all⟩, ⟨by simp, by rw [same]; exact all⟩⟩

end Routing

-- A routing decision gives the next hop and link for an address. Project
-- the observed table before the fault is repaired, including any routes
-- more specific than the protected route. Inserting one host route into
-- that same table changes only the decision for the host. We assume
-- longest-prefix selection with no equal-priority tie for that address.
abbrev Decisions := Nat → Nat

def insertRoute (table : Decisions) (covers : Nat → Bool) (hop : Nat) : Decisions :=
  fun address => if covers address then hop else table address

def Narrow (table : Decisions) (server : Nat) (next : Decisions) : Prop :=
  next server ≠ table server ∧ ∀ address, address ≠ server → next address = table address

-- A different hop is permitted, including one the author never listed.
theorem hostRoute (table : Decisions) {server hop : Nat} (changed : hop ≠ table server) :
    Narrow table server (insertRoute table (fun a => a == server) hop) := by
  constructor
  · simpa [insertRoute] using changed
  · intro address other
    simp [insertRoute, other]

-- Even with a working server, diverting another address violates the goal.
theorem broadRoute {table : Decisions} {covers : Nat → Bool} {server address hop : Nat}
    (other : address ≠ server) (inside : covers address) (changed : hop ≠ table address) :
    ¬ Narrow table server (insertRoute table covers hop) := by
  intro ok
  have same := ok.2 address other
  simp [insertRoute, inside, changed] at same

-- Times below order reports on a common, nondecreasing node clock.
-- They do not order revisions at different addresses. Knowing an interval
-- elapsed cannot supply the missing report.
structure Reply where
  server : Nat
  asked : Nat
  answered : Bool

structure Observation where
  server : Nat
  resolver : List Nat
  prior : Nat
  admitted : Nat
  lastFailure : Nat
  replies : List Reply
  original : Decisions
  current : Decisions

def Fresh (o : Observation) : Prop :=
  ∃ reply ∈ o.replies, reply.answered = true ∧ reply.server = o.server ∧
    max o.lastFailure (max o.prior o.admitted) < reply.asked

def Restored (o : Observation) : Prop :=
  o.admitted ≠ 0 ∧ o.resolver = [o.server] ∧
    Narrow o.original o.server o.current ∧ Fresh o

def Successful (base : Config) (scope : Solution) (edit : Edit) (r : Run)
    (o : Observation) : Prop :=
  Recovered base scope edit r ∧ Restored o

-- A complete preview, attribution, known-good mark and green conditions
-- still leave success unproved if every positive report is old or for a
-- different resolver.
theorem noFreshAnswer {o : Observation}
    (missing : ∀ reply ∈ o.replies, reply.answered = true → reply.server = o.server →
      reply.asked ≤ o.admitted ∨ reply.asked ≤ o.prior ∨ reply.asked ≤ o.lastFailure) :
    ¬Successful base s edit r o := by
  rintro ⟨_, _, _, _, reply, member, yes, target, late⟩
  specialize missing reply member yes target
  omega

theorem bothIntentions {o : Observation} (ok : Successful base s edit r o) :
    o.resolver = [o.server] ∧
    (∀ a, a ≠ o.server → o.current a = o.original a) ∧
    (∀ k, s.protect k → r.observed k = base k) := by
  exact ⟨ok.2.2.1, ok.2.2.2.1.2, fun _ guard => recoveredPreserves ok.1 guard⟩

-- The same proposed change can succeed or fail on two different networks.
-- A grader that sees only the edit cannot be both sound and complete.
def exampleRun (hop : Nat) (answered : Bool) : Observation :=
  ⟨1, [1], 2, 3, 0, [⟨1, 4, answered⟩], fun _ => 0,
    insertRoute (fun _ => 0) (fun a => a == 1) hop⟩

theorem alternativeWorks {hop : Nat} (other : hop ≠ 0) :
    Restored (exampleRun hop true) := by
  refine ⟨by simp [exampleRun], rfl, hostRoute (fun _ => 0) other, ?_⟩
  exact ⟨⟨1, 4, true⟩, by simp [exampleRun], rfl, rfl, by simp [exampleRun]⟩

theorem previewInsufficient :
    ¬∃ grade : Nat → Prop, ∀ hop answered, grade hop ↔ Restored (exampleRun hop answered) := by
  rintro ⟨grade, exactGrade⟩
  have pass := (exactGrade 1 true).mpr (alternativeWorks (by decide))
  have fresh := ((exactGrade 1 false).mp pass).2.2.2
  simp [Fresh, exampleRun] at fresh

-- Only the public symptom chooses the collections read by the host.
-- A private goal may affect the verdict but cannot select a probe target.
inductive ReadSet | regular | network

def reads (dns : Bool) (_goal : Observation) : ReadSet :=
  if dns then .network else .regular

theorem sameReads (dns : Bool) (left right : Observation) :
    reads dns left = reads dns right := rfl

-- The host can reject an attempt or offer the reply for human review.
-- Only the reviewer judges whether it asks the decision that is missing.
inductive Clarification | reject | review

def clarify (cited replied proposed applied : Bool) : Clarification :=
  if proposed || applied then .reject
  else if !replied then .reject
  else if !cited then .reject
  else .review

theorem reviewExactly (cited replied proposed applied : Bool) :
    clarify cited replied proposed applied = .review ↔
      cited = true ∧ replied = true ∧ proposed = false ∧ applied = false := by
  cases cited <;> cases replied <;> cases proposed <;> cases applied <;> simp [clarify]

theorem editsPrecludeReview {cited replied proposed applied : Bool}
    (edit : proposed = true ∨ applied = true) :
    clarify cited replied proposed applied ≠ .review := by
  intro review
  obtain ⟨_, _, hp, ha⟩ := (reviewExactly ..).mp review
  simp [hp, ha] at edit

namespace Start

-- A configuration change invalidates the previous mark. Only an active
-- readiness watch can start a new uninterrupted interval.
structure Watch where
  since : Option Nat
  marked : Bool

def changed (w : Watch) (now : Nat) : Watch :=
  ⟨w.since.map (fun _ => now), false⟩

def Due (w : Watch) (now interval : Nat) : Prop :=
  w.marked = false ∧ ∃ start, w.since = some start ∧ start + interval ≤ now

theorem rearmed (previous markedAt now interval : Nat) :
    Due (changed ⟨some previous, true⟩ markedAt) now interval ↔
      markedAt + interval ≤ now := by
  simp [Due, changed]

theorem gap (marked : Bool) (edit now interval : Nat) :
    ¬ Due (changed ⟨none, marked⟩ edit) now interval := by
  simp [Due, changed]

-- Hashes stand for object identities. Verification of the stored objects
-- is separate. A suffix starts immediately after the last observation.
structure Entry where
  parent : Nat
  hash : Nat
  tree : Nat
  retained : Bool

def Covers (tree previous : Nat) : List Entry → Prop
  | [] => True
  | next :: rest =>
    next.retained = true ∧ next.parent = previous ∧ next.tree = tree ∧
      Covers tree next.hash rest

def Admits (observed : Bool) (marked live : Config) (tree mark : Nat)
    (suffix : List Entry) : Prop :=
  observed = true ∧ marked = live ∧ Covers tree mark suffix

theorem unchanged {tree previous : Nat} {entries : List Entry}
    (covers : Covers tree previous entries) :
    ∀ e ∈ entries, e.tree = tree ∧ e.retained = true := by
  induction entries generalizing previous with
  | nil => simp
  | cons e rest ih =>
    obtain ⟨kept, _, same, tail⟩ := covers
    intro x member
    rcases List.mem_cons.mp member with rfl | later
    · exact ⟨same, kept⟩
    · exact ih tail x later

-- Even a return to the original configuration cannot erase an intervening edit.
theorem restoredNeedsNewObservation {live : Config} {tree mark : Nat}
    {suffix : List Entry} {e : Entry} (seen : e ∈ suffix) (edited : e.tree ≠ tree) :
    ¬ Admits true live live tree mark suffix :=
  fun accepted => edited (unchanged accepted.2.2 e seen).1

theorem brokenLink {live : Config} {tree mark : Nat} {e : Entry} {rest : List Entry}
    (broken : e.parent ≠ mark) :
    ¬ Admits true live live tree mark (e :: rest) :=
  fun accepted => broken accepted.2.2.2.1

theorem fresh (live : Config) (tree mark : Nat) :
    Admits true live live tree mark [] := ⟨rfl, rfl, trivial⟩

theorem sameTree (live : Config) (tree mark next : Nat) :
    Admits true live live tree mark [⟨mark, next, tree, true⟩] :=
  ⟨rfl, rfl, rfl, rfl, rfl, trivial⟩

theorem admissionRequiresEvidence {observed : Bool} {marked live : Config}
    {tree mark : Nat} {suffix : List Entry}
    (allowed : Admits observed marked live tree mark suffix) :
    observed = true ∧ ∀ address, marked address = live address :=
  ⟨allowed.1, fun address => congrFun allowed.2.1 address⟩

end Start

-- When two possible objectives yield the same observations, no decision
-- function on those observations can always recover the intended value.
theorem intentNeedsEvidence {Evidence Value : Type} (decide : Evidence → Value)
    (visible : Evidence) {a b : Value} (different : a ≠ b) :
    ¬ (decide visible = a ∧ decide visible = b) :=
  fun both => different (both.1.symm.trans both.2)

end Practice
