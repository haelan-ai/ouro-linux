-- SPDX-License-Identifier: MPL-2.0

/-! A decision concerns one exact proposal at a particular revision. A
host verifies the identities and supplies an injective description of the
scope, including its claims and versions. Publication is one atomic step. -/
namespace Intake

structure Vote where
  key : Nat
  accepted : Bool
  present : Bool

def ready (votes : List Vote) (before now : Nat) : Bool :=
  before == now && !votes.isEmpty && decide (votes.map Vote.key).Nodup &&
    votes.all (fun v => v.present && v.accepted)

def install {α : Type} (votes : List Vote) (before now : Nat) (old proposed : α) : α :=
  if ready votes before now then proposed else old

theorem changed {α : Type} (votes : List Vote) (before now : Nat) (old proposed : α)
    (h : before ≠ now) : install votes before now old proposed = old := by
  simp [install, ready, h]

theorem duplicate {α : Type} (votes : List Vote) (before now : Nat) (old proposed : α)
    (h : ¬ (votes.map Vote.key).Nodup) : install votes before now old proposed = old := by
  simp [install, ready, h]

theorem noPrefix {α : Type} (votes : List Vote) (before now : Nat) (old proposed : α)
    (v : Vote) (member : v ∈ votes) (bad : v.present = false ∨ v.accepted = false) :
    install votes before now old proposed = old := by
  unfold install
  split
  · next ok =>
      have all := (Bool.and_eq_true_iff.mp ok).2
      have hv := List.all_eq_true.mp all v member
      rcases bad with h | h <;> simp [h] at hv
  · rfl

theorem unanimous {α : Type} (votes : List Vote) (rev : Nat) (old proposed : α)
    (nonempty : votes ≠ []) (unique : (votes.map Vote.key).Nodup)
    (yes : ∀ v ∈ votes, v.present = true ∧ v.accepted = true) :
    install votes rev rev old proposed = proposed := by
  have h : ready votes rev rev = true := by
    simp [ready, nonempty, unique, List.all_eq_true]
    exact yes
  simp [install,h]

-- The observed log may contain writes after completion. Such a write
-- can invalidate trust in the answer, but can never reopen delegation.
inductive Stage where
  | waiting | running | acknowledged | done | failed | closed | expired
  deriving DecidableEq, Repr

def observe (s next : Stage) : Stage :=
  match s with
  | .waiting | .running => next
  | .acknowledged => if next = .running then .closed else next
  | .done | .failed => if next = s then s else .closed
  | _ => .closed

def inspect (s : Stage) (owner actual now deadline : Nat) : Stage :=
  if now ≥ deadline then .expired else if owner = actual then s else .closed

def delegates (s : Stage) (owner actual now deadline : Nat) (input output : Bool) : Bool :=
  input && output && decide (inspect s owner actual now deadline = .running)

theorem liveOnly (s : Stage) (owner actual now deadline : Nat) (input output : Bool) :
    delegates s owner actual now deadline input output = true ↔
      input = true ∧ output = true ∧ now < deadline ∧ owner = actual ∧ s = .running := by
  unfold delegates inspect
  split
  · next h => simp [Nat.not_lt.mpr h]
  · next h =>
    split <;> rename_i same <;> simp [Nat.lt_of_not_ge h, same, and_assoc]

def settled (s : Stage) : Prop := s = .done ∨ s = .failed ∨ s = .closed

theorem noReopening (s : Stage) (events : List Stage) (terminal : settled s) :
    settled (events.foldl observe s) := by
  induction events generalizing s with
  | nil => exact terminal
  | cons head tail ih =>
    apply ih
    rcases terminal with h | h | h <;> subst s <;> cases head <;> simp [settled, observe]

theorem wrongWriter (s : Stage) (owner actual now deadline : Nat) (input output : Bool)
    (h : owner ≠ actual) : delegates s owner actual now deadline input output = false := by
  simp [← Bool.not_eq_true, liveOnly, h]

theorem acknowledgmentCannotDelegate (owner actual now deadline : Nat) (input output : Bool) :
    delegates .acknowledged owner actual now deadline input output = false := by
  simp [← Bool.not_eq_true, liveOnly]

theorem closedAtDeadline (s : Stage) (owner actual deadline : Nat) :
    inspect s owner actual deadline deadline = .expired := by simp [inspect]

end Intake
