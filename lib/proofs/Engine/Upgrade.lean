-- SPDX-License-Identifier: MPL-2.0

import Engine.Release
import Client.Connection
import Client.Review

/- A signed program may have more than one approved composition. In a
greenhouse the same program can come with permission to read a gauge or
to operate a pump. A successful trial of the former cannot justify
trusting the latter.

Names stand for authenticated identities. The host checks signatures,
rechecks the stored contents, associates a result with the admission
that caused it, and verifies the freshness of a quote. We model which
of those observations may be joined, including across a restart. -/
namespace Upgrade
open Connection (Peer Work)

structure Composition where
  base : Nat
  measurement : Nat
  deriving DecidableEq

structure Selection where
  composition : Composition
  transfer : Nat
  slot : Nat
  deriving DecidableEq

structure Admission where
  peer : Peer
  work : Work
  selected : Selection
  deriving DecidableEq

inductive Trial where
  | committed | rolledBack | incomplete
  deriving DecidableEq

structure Quote where
  peer : Peer
  measurement : Nat
  deriving DecidableEq

/-- A release approval names the complete composition. A transfer
    acknowledgment also identifies the occurrence of this upload. -/
def stage (approved : Composition) (transfer : Nat) (report : Selection) : Option Selection :=
  if report.composition = approved ∧ report.transfer = transfer then some report else none

/-- The Engine may have restarted. The issuing installation and the
    particular admission must still be recognizable in its answer. -/
def finish (asked reported : Admission) (trial : Trial) : Option Admission :=
  if trial = .committed ∧ asked = reported then some asked else none

def confirm (done : Admission) (quote : Option Quote) : Option Nat :=
  let expected := done.selected.composition.measurement
  if quote = some ⟨done.peer, expected⟩ then some expected else none

def authorize (approved : Composition) (transfer : Nat) (asked reported : Admission)
    (trial : Trial) (quote : Option Quote) : Option Nat := do
  let selected ← stage approved transfer asked.selected
  let done ← finish { asked with selected } reported trial
  confirm done quote

/-- This is an equivalence. It also rules out accidentally refusing the
    exact positive history. An absent or unverified quote is represented
    by none. -/
theorem exactHistory (approved : Composition) (transfer : Nat) (a r : Admission)
    (t : Trial) (q : Option Quote) (measurement : Nat) :
    authorize approved transfer a r t q = some measurement ↔
      a.selected.composition = approved ∧ a.selected.transfer = transfer ∧
      t = .committed ∧ a = r ∧ q = some ⟨a.peer, approved.measurement⟩ ∧
      measurement = approved.measurement := by
  by_cases hs : a.selected.composition = approved ∧ a.selected.transfer = transfer
  · rcases hs with ⟨he, ht⟩
    by_cases hc : t = .committed ∧ a = r
    · rcases hc with ⟨rfl, rfl⟩
      simp [authorize, stage, finish, confirm, he, ht, eq_comm]
    · simp [authorize, stage, finish, he, ht, hc]
      exact fun h₁ h₂ => False.elim (hc ⟨h₁,h₂⟩)
  · simp [authorize, stage, hs]
    exact fun h₁ h₂ => False.elim (hs ⟨h₁,h₂⟩)

/-- An observation counts only while this particular admission remains
    healthy and its evidence can be recorded. The host supplies a monotonic
    clock and a new signature check at the end of the interval. -/
def observe (previous : Option (Admission × Nat)) (current : Admission)
    (now interval : Nat) (healthy reverified : Bool) : Option (Admission × Nat) × Bool :=
  if healthy then
    match previous with
    | none => (some (current, now), false)
    | some (prior, start) =>
      if prior ≠ current then (some (current, now), false)
      else if start + interval ≤ now then (none, reverified)
      else (previous, false)
  else (none, false)

theorem noInheritedTime (old current : Admission) (start now interval : Nat)
    (healthy reverified : Bool) (changed : old ≠ current) :
    (observe (some (old,start)) current now interval healthy reverified).2 = false := by
  cases healthy <;> simp [observe, changed]

theorem settled (previous : Option (Admission × Nat)) (current : Admission)
    (now interval : Nat) (healthy reverified : Bool) :
    (observe previous current now interval healthy reverified).2 = true ↔
      healthy = true ∧ reverified = true ∧
      ∃ start, previous = some (current,start) ∧ start + interval ≤ now := by
  cases previous with
  | none => cases healthy <;> simp [observe]
  | some pair =>
    obtain ⟨old,start⟩ := pair
    by_cases same : old = current
    · subst old
      by_cases ready : start + interval ≤ now <;> cases healthy <;> simp [observe, ready]
    · cases healthy <;> simp [observe, same]

/-- The previous file is replaced only if the trust basis is still current.
    A concurrent operator's decision is never reverted to an older value. -/
def save (current : Nat) (unchanged : Bool) (decision : Option Nat) : Nat :=
  if unchanged then decision.getD current else current

theorem replacementRequiresEvidence {current : Nat} {unchanged : Bool} {decision : Option Nat}
    (changed : save current unchanged decision ≠ current) :
    unchanged = true ∧ decision = some (save current unchanged decision) := by
  cases unchanged <;> cases decision <;> simp_all [save]

theorem rollbackKeepsPin (current : Nat) (unchanged : Bool) (approved : Composition)
    (transfer : Nat) (a r : Admission) (q : Option Quote) :
    save current unchanged (authorize approved transfer a r .rolledBack q) = current := by
  have refused : authorize approved transfer a r .rolledBack q = none := by
    cases h : authorize approved transfer a r .rolledBack q with
    | none => rfl
    | some n => exact False.elim (by have bad := (exactHistory _ _ _ _ _ _ _).mp h; simp at bad)
  simp [refused, save]

/-- Even if both selections are legitimate, a base comparison loses the
    difference between them. This is an explicit counterexample. -/
theorem sameBaseIsInsufficient :
    ∃ first second : Composition, first.base = second.base ∧
      first.measurement ≠ second.measurement ∧ stage first 3 ⟨second,3,1⟩ = none :=
  ⟨⟨1,7⟩, ⟨1,8⟩, by decide⟩

/-- The review names an organization, the anchors it saw, and one
    immutable composition. A successful history starting at this review
    ends at that same composition even if another lawful release has the
    same base. The host checks that the preview faithfully renders the
    bytes and that signatures bind the identities in this model. -/
def document (c : Composition) : Review.Document := .setting c.base c.measurement

theorem reviewedThroughBoot {organization anchors destination current transfer m : Nat}
    {permitted : Bool} {reviewed signed : Composition} {a r : Admission} {t : Trial} {q : Option Quote}
    (issued : Review.submit ⟨organization, anchors, [document reviewed]⟩
      destination current permitted = some [document signed])
    (kept : authorize signed transfer a r t q = some m) :
    organization = destination ∧ anchors = current ∧ permitted = true ∧
      signed = reviewed ∧ r.selected.composition = reviewed ∧
      r.work = a.work ∧ q = some ⟨a.peer, reviewed.measurement⟩ ∧ m = reviewed.measurement := by
  obtain ⟨ho, ha, hp, hd⟩ := (Review.exactSubmission _ _ _ _ _).mp issued
  have same : signed = reviewed := by
    cases signed
    cases reviewed
    simp [document] at hd
    simp [hd]
  obtain ⟨hc, _, _, hr, hq, hm⟩ := (exactHistory _ _ _ _ _ _ _).mp kept
  subst signed
  subst r
  exact ⟨ho, ha, hp, rfl, hc, rfl, hq, hm⟩

/-- A later quote does not relax the requirements on the release itself. -/
theorem checkedLaunch {policy : Library.Policy} {base : Definitions.Catalog}
    {plan : Release.Plan} {steward : Nat} {valid : Definitions.Catalog → Bool}
    {boot : Release.Boot} {approved : Composition} {transfer : Nat}
    {a r : Admission} {t : Trial} {q : Option Quote} {m : Nat}
    (ok : Release.launch policy base plan steward (authorize approved transfer a r t q).isSome valid = some boot)
    (observed : q = some ⟨a.peer,m⟩) :
    m = approved.measurement ∧ valid boot.catalog = true ∧
      Release.enroll steward [] plan.participants = some boot.grants := by
  obtain ⟨checked, hv, _, hg⟩ := Release.checked ok
  cases h : authorize approved transfer a r t q with
  | none => simp [h] at checked
  | some n =>
    obtain ⟨_, _, _, _, hq, _⟩ := (exactHistory _ _ _ _ _ _ _).mp h
    rw [observed] at hq
    exact ⟨by simpa using hq, hv, hg⟩
end Upgrade

namespace Upgrade.Persistence

/- A report belongs to this boot. The platform authenticates the writer,
   reads the durable selection back, and checks the identity of a failure
   before assigning its audit address. The report is complete or invalid. -/
structure Report where
  running : List Nat
  selected : List Nat
  valid : Bool

inductive Access where
  | unknown
  | trial (slot : Nat)
  | current
  deriving DecidableEq

def access (r : Report) : Access :=
  match r.valid, r.running, r.selected with
  | true, [a], [b] => if a = b then .current else .trial a
  | _, _, _ => .unknown

theorem writeRequiresAgreement (r : Report) :
    access r = .current ↔
      r.valid = true ∧ ∃ a, r.running = [a] ∧ r.selected = [a] := by
  unfold access
  split
  · split <;> simp_all
    exact Ne.symm (by assumption)
  · simp_all

/-- A saved configuration and the exact bytes at every address.
    A terminal failure can replace one audit row in the original tree.
    There is no retention or recoding step on this path. -/
structure Snapshot where
  config : Nat
  rows : Nat → Option Nat

def persist (base candidate : Snapshot) (a : Access)
    (audit : Nat → Nat) (failure : Option Nat) : Snapshot :=
  match a, failure with
  | .current, _ => candidate
  | .trial slot, some detail =>
    {base with rows := fun k => if k = audit slot then some detail else base.rows k}
  | _, _ => base

theorem rollback (base candidate : Snapshot) (slot : Nat) (audit : Nat → Nat)
    (failure : Option Nat) :
    let after := persist base candidate (.trial slot) audit failure
    after.config = base.config ∧ ∀ k, k ≠ audit slot → after.rows k = base.rows k := by
  cases failure <;> simp [persist] <;> intro k h <;> simp [h]

theorem noCandidateInfluence (base x y : Snapshot) (a : Access)
    (audit : Nat → Nat) (failure : Option Nat) (held : a ≠ .current) :
    persist base x a audit failure = persist base y a audit failure := by
  cases a <;> cases failure <;> simp_all [persist]

/-- A shutdown, restart, or interrupted update can expose an arbitrary
    prefix of attempts. Any number of uncommitted snapshots preserves
    the old configuration and every application row. -/
theorem anyPrefix (base : Snapshot) (audit : Nat → Nat)
    (attempts : List (Snapshot × Nat × Option Nat)) (k : Nat)
    (application : ∀ slot, k ≠ audit slot) :
    let after := attempts.foldl
      (fun s step => persist s step.1 (.trial step.2.1) audit step.2.2) base
    after.config = base.config ∧ after.rows k = base.rows k := by
  induction attempts generalizing base with
  | nil => exact ⟨rfl, rfl⟩
  | cons a rest ih =>
    have same := rollback base a.1 a.2.1 audit a.2.2
    have tail := ih (persist base a.1 (.trial a.2.1) audit a.2.2)
    exact ⟨tail.1.trans same.1, tail.2.trans (same.2 k (application _))⟩

end Upgrade.Persistence

namespace Upgrade.Handoff

inductive Phase where
  | serving | preparing | quiescing

inductive Work where
  | change | transition | bulkRead | essential

def admits : Phase → Work → Bool
  | .serving, _ | _, .essential | .preparing, .bulkRead => true
  | _, _ => false

theorem pathOpen (p : Phase) : admits p .essential = true := by cases p <;> rfl

theorem exclusive (p : Phase) (held : p ≠ .serving) :
    admits p .transition = false ∧ admits p .change = false := by
  cases p <;> simp_all [admits]

-- The flag changes before entering the transport. The response has
-- no input to the next decision to send.
def dispatch (sent : Bool) : Bool × Bool := (true, !sent)

def writes : Nat → Bool → Nat
  | 0, _ => 0
  | n+1, sent =>
    (if (dispatch sent).2 then 1 else 0) + writes n (dispatch sent).1

theorem afterSend (polls : Nat) : writes polls true = 0 := by
  induction polls <;> simp_all [writes, dispatch]

theorem once (polls : Nat) : writes (polls+1) false = 1 := by
  simp [writes, dispatch, afterSend]

inductive Answer where
  | silence | receipt (id : Nat) | refusal
  deriving DecidableEq

inductive Outcome where
  | observe | confirmed (id : Nat) | rejected | unconfirmed
  deriving DecidableEq

-- id stands for the entire verified witness supplied by the host.
def decideStep : Answer → Bool → Outcome
  | .refusal, _ => .rejected
  | _, false => .unconfirmed
  | .silence, true => .observe
  | .receipt id, true => .confirmed id

def run : List (Answer × Bool) → Outcome
  | [] => .observe
  | (a, withinBudget) :: rest =>
    match decideStep a withinBudget with
    | .observe => run rest
    | stop => stop

theorem exactWitness (xs : List (Answer × Bool)) (id : Nat) :
    run xs = .confirmed id →
    ∃ n tail, xs = List.replicate n (.silence, true) ++ (.receipt id, true) :: tail := by
  induction xs with
  | nil => simp [run]
  | cons head rest ih =>
    rcases head with ⟨a,b⟩
    cases a <;> cases b <;> simp [run, decideStep]
    · intro h
      obtain ⟨n, tail, rfl⟩ := ih h
      exact ⟨n+1, tail, by simp [List.replicate_succ]⟩
    · intro h
      subst_vars
      exact ⟨0, rest, rfl⟩

-- Conditional liveness. No requirement on the number of missing
-- replies. A timely witness after any finite prefix suffices.
theorem progress (n : Nat) (xs : List (Answer × Bool)) :
    run (List.replicate n (.silence, true) ++ xs) = run xs := by
  induction n <;> simp_all [List.replicate_succ, run, decideStep]

theorem eventuallyConfirmed (n id : Nat) (rest : List (Answer × Bool)) :
    run (List.replicate n (.silence, true) ++ (.receipt id, true) :: rest) =
      .confirmed id := by rw [progress]; rfl

theorem closedDeadline (n id : Nat) (a : Answer) (rest : List (Answer × Bool)) :
    run (List.replicate n (.silence, true) ++ (a, false) :: rest) ≠ .confirmed id := by
  rw [progress]
  cases a <;> simp [run, decideStep]

end Upgrade.Handoff
