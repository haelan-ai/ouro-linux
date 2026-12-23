-- SPDX-License-Identifier: MPL-2.0

import Engine.Admission

/- A gardener asks to have a vent inspected. The connection can break
   before the greenhouse accepts the request or while the reply is on
   its way back. Sending again could start a second inspection.

   A normal submission gets one decision for the entire change. A boot
   restore can report partial recovery and falls outside this model.
   Key denotes the identity of an admitted request. The host must preserve
   that identity when it looks up the corresponding reservation. -/
namespace Submission
open Intake (Stage)

variable {Key : Type}

inductive Delivery (Key : Type) where
  -- Only the experiment knows which side of the commit lost the reply.
  | interrupted (committed : Bool)
  -- Keep the rejected entries from the verdicts in the received reply.
  | received (committed : Bool) (rejections : List Key) (request : Option Key)

inductive Decision (Key : Type) where
  | notSent
  | unknown
  | refused
  | accepted (request : Option Key)
  deriving DecidableEq

def classify : Delivery Key → Decision Key
  | .interrupted _ => .unknown
  | .received false _ _ => .refused
  | .received true [] request => .accepted request
  | .received true (_ :: _) _ => .unknown

theorem accepted (reply : Delivery Key) (request : Option Key) :
    classify reply = .accepted request ↔ reply = .received true [] request := by
  cases reply with
  | interrupted => simp [classify]
  | received committed rejections =>
    cases committed <;> cases rejections <;> simp [classify]

-- A refusal can stand on its own. A positive decision contradicting
-- even one verdict cannot establish what happened.
theorem refusal (rejections : List Key) (request : Option Key) :
    classify (.received false rejections request) = .refused := rfl

theorem contradictory (rejections : List Key) (request : Option Key)
    (conflict : rejections ≠ []) :
    classify (.received true rejections request) = .unknown := by
  cases rejections with
  | nil => contradiction
  | cons => rfl

-- Every attempt to infer commitment from this answer alone must be
-- wrong in at least one of the two possible histories.
theorem uncertainty (predict : Decision Key → Bool) :
    ¬ ∀ committed, predict (classify (.interrupted committed)) = committed := by
  intro always
  have impossible : false = true := (always false).symm.trans (always true)
  contradiction

-- A plan can send again after seeing a reply. Count calls to the
-- transport, which can behave differently on each successive call.
inductive Plan (Key : Type) where
  | finish (answer : Decision Key)
  | send (next : Delivery Key → Plan Key)

def run (transport : Nat → Delivery Key) : Plan Key → Nat → Nat × Decision Key
  | .finish answer, n => (n, answer)
  | .send next, n => run transport (next (transport n)) (n + 1)

def submit (prepared : Bool) : Plan Key :=
  if prepared then .send (fun reply => .finish (classify reply)) else .finish .notSent

-- Count only sends by this client. The host and transport may have
-- their own behavior beyond this interface.
theorem oneShot (transport : Nat → Delivery Key) (prepared : Bool) :
    run transport (submit prepared) 0 =
      if prepared then (1, classify (transport 0)) else (0, .notSent) := by
  cases prepared <;> rfl

variable [DecidableEq Key]

-- The Ring checks inspection and tracking rights on the input and its
-- reserved output at observation time. Admission supplies neither grant.
def outcome (answer : Decision Key) (key : Key) (input output : Bool)
    (observed : Option Stage) : Option Stage :=
  if answer = .accepted (some key) ∧ input ∧ output then observed else none

-- The same equivalence guarantees both confidentiality and availability.
-- Every disclosed stage is preserved, including failure and expiry.
theorem exactOutcome (answer : Decision Key) (key : Key) (input output : Bool)
    (observed : Option Stage) (stage : Stage) :
    outcome answer key input output observed = some stage ↔
      answer = .accepted (some key) ∧ input ∧ output ∧ observed = some stage := by
  unfold outcome
  split <;> grind

-- Even a complete, positive response to the submission cannot establish
-- success while the owner is running or has only acknowledged receipt.
theorem success (transport : Nat → Delivery Key) (prepared : Bool)
    (key : Key) (input output : Bool) (observed : Option Stage) :
    outcome (run transport (submit prepared) 0).2 key input output observed = some .done ↔
      prepared ∧ transport 0 = .received true [] (some key) ∧
        input ∧ output ∧ observed = some .done := by
  rw [oneShot, exactOutcome]
  cases prepared with
  | false => simp
  | true => simp [accepted]

/-- Publication can be late. An explicit refusal claiming to have an
    accepted entry waiting for publication is an inconsistent reply. -/
def reported (pending : Bool) (answer : Decision Key) : Decision Key :=
  match answer with
  | .refused => if pending then .unknown else .refused
  | other => other

omit [DecidableEq Key] in
theorem sameReceipt (pending : Bool) (answer : Decision Key) (request : Option Key) :
    reported pending answer = .accepted request ↔ answer = .accepted request := by
  cases answer <;> cases pending <;> simp [reported]

theorem sameDisclosure (pending : Bool) (answer : Decision Key) (key : Key)
    (input output : Bool) (observed : Option Stage) :
    outcome (reported pending answer) key input output observed =
      outcome answer key input output observed := by
  simp only [outcome, sameReceipt]

end Submission
