-- SPDX-License-Identifier: MPL-2.0

import Client.Submission

/- A gardener comes back to check on a vent inspection. The greenhouse
   can move to another address. A different greenhouse can also take over
   the old address. Even the original greenhouse can restart its Engine
   and accept another inspection under the same name.

   We assume the host verifies the evidence and binds its contents to the
   session that supplied it. Session and Engine identifiers distinguish
   instances. Within an Engine each admission has a unique identifier.
   The natural numbers below stand for those identities. -/
namespace Connection
open Intake (Stage)

structure Peer where
  issuer : Nat
  identity : Nat
  deriving DecidableEq

structure Work where
  key : Nat
  admission : Nat
  deriving DecidableEq

structure Receipt where
  peer : Peer
  engine : Nat
  work : Work

structure Evidence where
  session : Nat
  peer : Peer
  engine : Nat

structure Link where
  route : Nat
  session : Nat
  evidence : Option Evidence

-- One transport instance can bind its first session. A failed attempt
-- to substitute a new session leaves the original binding in place.
def bindSession : Option Nat → Nat → Option Nat × Bool
  | none, session => (some session, true)
  | some held, session => (some held, decide (held = session))

theorem refuseReplacement (held next : Nat) (changed : held ≠ next) :
    bindSession (some held) next = (some held, false) := by
  simp [bindSession, changed]

theorem bindingPersists (held : Nat) (attempts : List Nat) :
    attempts.foldl (fun saved s => (bindSession saved s).1) (some held) = some held := by
  induction attempts with
  | nil => rfl
  | cons next rest ih => exact ih

-- A fresh transport can establish its own session. First recover the
-- Engine identified by the expected peer on this particular session.
def current (expected : Peer) (link : Link) : Option Nat :=
  match link.evidence with
  | none => none
  | some e =>
    if e.session = link.session ∧ e.peer = expected then some e.engine else none

def connected (expected : Peer) (link : Link) : Bool :=
  (current expected link).isSome

def continuous (receipt : Receipt) (link : Link) (work : Work) : Bool :=
  decide (current receipt.peer link = some receipt.engine ∧ receipt.work = work)

theorem exactEvidence (expected : Peer) (link : Link) (engine : Nat) :
    current expected link = some engine ↔
      link.evidence = some ⟨link.session, expected, engine⟩ := by
  cases h : link.evidence with
  | none => simp [current, h]
  | some e =>
    cases e
    simp [current, h] <;> grind

theorem stale (expected : Peer) (link : Link) (e : Evidence) (old : e.session ≠ link.session) :
    connected expected { link with evidence := some e } = false := by
  simp [connected, current, old]

-- A route can change without affecting the identity of the work.
theorem reroute (receipt : Receipt) (link : Link) (work : Work) (route : Nat) :
    continuous receipt { link with route } work = continuous receipt link work := rfl

-- A new session can resume the inspection wherever the greenhouse moved.
-- The same test also rules out every mismatched or missing report.
theorem exactContinuity (r : Receipt) (link : Link) (work : Work) :
    continuous r link work = true ↔
      link.evidence = some ⟨link.session, r.peer, r.engine⟩ ∧ r.work = work := by
  simp [continuous, exactEvidence]

-- Even the same route, Engine number and exact work cannot establish
-- continuity if the peer differs in either its issuer or its identity.
theorem replacement (r : Receipt) (route session : Nat) (other : Peer) (changed : other ≠ r.peer) :
    continuous r ⟨route, session, some ⟨session, other, r.engine⟩⟩ r.work = false := by
  simp [continuous, current, changed]

-- A restart permits a fresh connection. The old receipt cannot follow it.
theorem restart (r : Receipt) (route session next : Nat) (changed : next ≠ r.engine) :
    let link : Link := ⟨route, session, some ⟨session, r.peer, next⟩⟩
    connected r.peer link = true ∧ continuous r link r.work = false := by
  simp [connected, continuous, current, changed]

-- Even a reader who knows the route, peer, Engine and request key cannot
-- tell two admissions apart without some further evidence.
theorem keyInsufficient (r : Receipt) (route session : Nat)
    (predict : Nat → Peer → Nat → Nat → Bool) :
    ¬ ∀ admission : Nat, predict route r.peer r.engine r.work.key =
      continuous r ⟨route, session, some ⟨session, r.peer, r.engine⟩⟩ ⟨r.work.key, admission⟩ := by
  intro always
  have conflict := (always r.work.admission).symm.trans (always r.work.admission.succ)
  rcases r with ⟨peer, engine, ⟨key, admission⟩⟩
  simp [continuous, current] at conflict

-- The client already holds a receipt. The Ring still checks both grants
-- when disclosing an outcome. A change of route supplies neither grant.
def observe (r : Receipt) (link : Link) (work : Work) (input output : Bool)
    (reported : Option Stage) : Option Stage :=
  if current r.peer link = some r.engine then
    Submission.outcome (.accepted (some r.work)) work input output reported
  else none

theorem exactObservation (r : Receipt) (link : Link) (work : Work) (input output : Bool)
    (reported : Option Stage) (stage : Stage) :
    observe r link work input output reported = some stage ↔
      continuous r link work ∧ input ∧ output ∧ reported = some stage := by
  by_cases live : current r.peer link = some r.engine
  · simp [observe, live, Submission.exactOutcome, continuous]
  · simp [observe, live, continuous]

-- An owner may keep an answer through a planned restart. The caller
-- checks a public occurrence ID, independent of the live reservation.
-- We model an injective encoding of the three parts as a product.
structure Retained where
  peer : Peer
  name : Nat × Nat × Nat
  subject : Nat
  deriving DecidableEq

def follows (asked answer : Retained) (session : Nat) (e : Option Evidence) : Bool :=
  connected asked.peer ⟨0, session, e⟩ && decide (asked = answer)

-- The same installation can accept the same subject at the same second
-- with the same counter. A fresh occurrence still distinguishes the jobs.
theorem repeatedClock (peer : Peer) (seconds number first second subject session : Nat)
    (fresh : first ≠ second) (e : Option Evidence) :
    follows ⟨peer, (seconds, number, first), subject⟩
      ⟨peer, (seconds, number, second), subject⟩ session e = false := by
  simp [follows, fresh]

-- The retained report can survive a change of Engine. It still needs
-- fresh evidence of the peer and the exact name and subject.
theorem retainedAnswer (r : Retained) (answer : Retained) (session engine : Nat) :
    follows r answer session (some ⟨session, r.peer, engine⟩) = true ↔ r = answer := by
  simp [follows, connected, current]

end Connection
