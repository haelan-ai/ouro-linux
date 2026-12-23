-- SPDX-License-Identifier: MPL-2.0

import Requests

/- Ordinary collections in one namespace. An address is an opaque key.
   Its number can change, including when the first facet is added. A
   writer's authority comes from the image. The reader is a separate
   client whose read and execute grants have already been scoped. -/
namespace Explicit

inductive Role where
  | observation | setting | request
  deriving DecidableEq

structure Contract where
  key : Nat
  role : Role
  result : Option Nat

structure Grants where
  writer : Nat → Option Nat
  judge : Bool
  read : Bool
  execute : Bool

structure Decision where
  claim : Bool
  publish : Bool
  read : Bool
  reference : Bool
  act : Bool
  deriving DecidableEq

def eligible (g : Grants) (who : Nat) (c : Contract) : Bool :=
  match g.writer c.key with
  | some owner => decide (owner = who)
  | none => g.judge && decide (c.role = .setting)

def route (g : Grants) (who : Nat) (c : Contract) : Bool :=
  match c.role, c.result with
  | .request, some k => decide (k ≠ c.key ∧ g.writer k = some who)
  | .request, none => false
  | _, none => true
  | _, some _ => false

def verdict (g : Grants) (who : Nat) (c : Contract) : Decision :=
  let claim := eligible g who c
  let publish := claim && route g who c
  let read := publish && g.read && decide (c.role ≠ .request)
  ⟨claim, publish, read, read && decide (c.role = .observation),
    publish && g.execute && decide (c.role = .request)⟩

theorem writerRequired (g : Grants) (who : Nat) (c : Contract)
    (ordinary : c.role ≠ .setting) (accepted : (verdict g who c).publish = true) :
    g.writer c.key = some who := by
  cases h : g.writer c.key with
  | none => simp [verdict, eligible, h, ordinary] at accepted
  | some w =>
    have eq : w = who := by simpa [eligible, h] using (Bool.and_eq_true _ _).mp accepted |>.1
    rw [eq]

theorem explicitReply (g : Grants) (who : Nat) (c : Contract)
    (acted : (verdict g who c).act = true) :
    g.execute = true ∧ g.writer c.key = some who ∧
    ∃ k, c.result = some k ∧ k ≠ c.key ∧ g.writer k = some who := by
  have h : (verdict g who c).publish = true ∧ g.execute = true ∧ c.role = .request := by
    simpa [verdict, and_assoc] using acted
  refine ⟨h.2.1, writerRequired g who c (by simp [h.2.2]) h.1, ?_⟩
  have ok := h.1
  cases hr : c.result with
  | none => simp [verdict, route, h.2.2, hr] at ok
  | some k =>
    simp [verdict, route, h.2.2, hr] at ok
    exact ⟨k, rfl, ok.2⟩

theorem referenceNeedsEvidence (g : Grants) (who : Nat) (c : Contract)
    (used : (verdict g who c).reference = true) :
    (verdict g who c).read = true ∧ g.read = true ∧ c.role = .observation := by
  have h : (verdict g who c).read = true ∧ c.role = .observation := by
    simpa [verdict] using used
  have read := h.1
  simp [verdict, h.2] at read
  exact ⟨h.1, read.2, h.2⟩

def Contract.rename (c : Contract) (f : Nat → Nat) : Contract :=
  { c with key := f c.key, result := c.result.map f }

structure Corresponds (old fresh : Grants) (f : Nat → Nat) : Prop where
  distinct : ∀ x y, f x = f y ↔ x = y
  writers : ∀ k, fresh.writer (f k) = old.writer k
  judges : fresh.judge = old.judge
  reads : fresh.read = old.read
  acts : fresh.execute = old.execute

theorem transport {old fresh : Grants} {f : Nat → Nat} (h : Corresponds old fresh f)
    (who : Nat) (c : Contract) :
    verdict fresh who (c.rename f) = verdict old who c := by
  cases c with
  | mk k role reply =>
    cases role <;> cases reply <;>
      simp [verdict, eligible, route, Contract.rename, h.writers, h.judges,
        h.reads, h.acts, ne_eq, h.distinct]

def permits (g : Grants) (w : Nat) (c : Contract) (r : Requests.Request) :=
  (verdict g w c).act && decide (c.result = some r.result)

-- A successful decision still needs an open admission. Relabel all
-- historical events as well as the grant and the two endpoints.
theorem sameDelegation {old fresh : Grants} {f : Nat → Nat} (h : Corresponds old fresh f)
    (c : Contract) (r : Requests.Request) (events : List Requests.Event) (t w : Nat) :
    Requests.authority (r.rename f)
      (Requests.follow (r.rename f) .waiting (events.map (fun e => e.rename f))) t w
      (permits fresh w (c.rename f) (r.rename f)) =
    Requests.authority r (Requests.follow r .waiting events) t w (permits old w c r) := by
  have same : permits fresh w (c.rename f) (r.rename f) = permits old w c r := by
    unfold permits
    rw [transport h]
    cases hr : c.result <;> simp [Contract.rename, Requests.Request.rename, hr, h.distinct]
  rw [same]
  exact Requests.same_authority r events t w _ f h.distinct

#print axioms writerRequired
#print axioms explicitReply
#print axioms referenceNeedsEvidence
#print axioms transport
#print axioms sameDelegation
end Explicit
