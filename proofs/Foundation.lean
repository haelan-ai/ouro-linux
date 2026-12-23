-- SPDX-License-Identifier: MPL-2.0

/-! ## Piece 22. A shared allowance

The intake sees a single ordered list of eligible requests. It takes a
prefix, stopping at the first it cannot afford. A later request cannot
jump the queue. The cost of each request is given by the contract.

All units are whole. The theorems concern one allowance between grants
or refills. Two readers of a stale balance do not form one intake. -/

namespace Foundation

variable {α : Type}

/-- Keep the request itself so the answer can name its cause. -/
def take (cost : α → Nat) (left : Nat) : List α → List α × Nat
  | [] => ([], left)
  | x :: xs =>
    if cost x ≤ left then
      let rest := take cost (left - cost x) xs
      (x :: rest.1, rest.2)
    else ([], left)

/-- All units are accounted for, including those left unspent. -/
theorem conservation (cost : α → Nat) (left : Nat) (xs : List α) :
    ((take cost left xs).1.map cost).sum + (take cost left xs).2 = left := by
  induction xs generalizing left with
  | nil => simp [take]
  | cons x xs ih =>
    by_cases h : cost x ≤ left
    · have rest := ih (left - cost x)
      simp only [take, ite_eq_left h, List.map_cons, List.sum_cons]
      omega
    · simp [take, h]

/-- A proof of conservation alone would allow the intake to deny everything.
Here every request in the affordable prefix gets through, in order, with
its original identity. If anyone waits, the next request costs too much. -/
theorem first_waiter (cost : α → Nat) (left : Nat) (xs : List α) :
    ∃ waiting, (take cost left xs).1 ++ waiting = xs ∧
      ∀ x tail, waiting = x :: tail → (take cost left xs).2 < cost x := by
  induction xs generalizing left with
  | nil => exact ⟨[], rfl, by simp⟩
  | cons x xs ih =>
    by_cases h : cost x ≤ left
    · obtain ⟨waiting, eq, stop⟩ := ih (left - cost x)
      exact ⟨waiting, by simp [take, h, eq], by simpa only [take, ite_eq_left h] using stop⟩
    · refine ⟨x :: xs, by simp [take, h], ?_⟩
      intro y tail eq
      cases eq
      simpa [take, h] using Nat.lt_of_not_ge h

/-- Two successive groups of rules may use the same grant. The second
group sees the balance left by the first, even when their costs differ. -/
theorem shared_limit (cost : α → Nat) (left : Nat) (xs ys : List α) :
    let first := take cost left xs
    let second := take cost first.2 ys
    (first.1.map cost).sum + (second.1.map cost).sum ≤ left := by
  have a := conservation cost left xs
  have b := conservation cost (take cost left xs).2 ys
  dsimp only
  omega

/-- The serialization assumption is necessary. Two independent readers
can each spend one unit when there is only one unit to spend. -/
theorem stale_balance :
    ((take id 1 [1]).1 ++ (take id 1 [1]).1).sum > 1 := by decide

/-! Who may use the allowance?

One contract binds a caller, a target, an operation and the evidence
that may prompt it. A rule is a value. The list approved by a person
comes from outside the request. Comparing complete values prevents a
candidate from inheriting approval by reusing a name.

The host supplies authenticated identities and observations, the
current time, the current grant, and the verified list. The evaluator
does not verify signatures, read a clock, or perform an effect. -/

structure Rule where
  name : Nat
  target : Nat
  operation : Nat
  units : Nat
  below : Bool
  threshold : Nat
  deriving DecidableEq

structure Contract where
  caller : Nat
  target : Nat
  operation : Nat
  writer : Nat
  signal : Nat
  maxAge : Nat
  approved : List Rule

structure Sample where
  writer : Nat
  target : Nat
  signal : Nat
  tick : Nat
  value : Nat

structure Request where
  caller : Nat
  rule : Rule
  sample : Sample

def triggered (r : Rule) (value : Nat) : Bool :=
  if r.below then value < r.threshold else r.threshold < value

def eligible (c : Contract) (now : Nat) (q : Request) : Bool :=
  decide (q.rule ∈ c.approved) &&
  q.caller == c.caller && q.rule.target == c.target &&
  q.rule.operation == c.operation && decide (0 < q.rule.units) &&
  q.sample.writer == c.writer && q.sample.target == c.target &&
  q.sample.signal == c.signal && decide (q.sample.tick ≤ now) &&
  decide (now - q.sample.tick ≤ c.maxAge) && triggered q.rule q.sample.value

def charge (q : Request) := q.rule.units

def admit (c : Contract) (now left : Nat) (requests : List Request) :=
  take charge left (requests.filter (eligible c now))

/-- Even with arbitrary proposals, each admitted request has its
original cause, approval, exact scope, and fresh supporting evidence. -/
theorem supported {c : Contract} {now left : Nat} {requests : List Request}
    {q : Request} (inAnswer : q ∈ (admit c now left requests).1) :
    q ∈ requests ∧ q.rule ∈ c.approved ∧
    q.caller = c.caller ∧ q.rule.target = c.target ∧ q.rule.operation = c.operation ∧
    0 < q.rule.units ∧ q.sample.writer = c.writer ∧ q.sample.target = c.target ∧
    q.sample.signal = c.signal ∧ q.sample.tick ≤ now ∧ now - q.sample.tick ≤ c.maxAge ∧
    triggered q.rule q.sample.value = true := by
  obtain ⟨waiting, eq, _⟩ := first_waiter charge left (requests.filter (eligible c now))
  have member : q ∈ requests.filter (eligible c now) := by
    rw [← eq]
    exact List.mem_append_left _ inAnswer
  simpa only [List.mem_filter, eligible, Bool.and_eq_true, decide_eq_true_eq,
    beq_iff_eq, and_assoc] using member

theorem within_allowance (c : Contract) (now left : Nat) (requests : List Request) :
    let result := admit c now left requests
    (result.1.map charge).sum + result.2 = left :=
  conservation charge left _

/-- The filter and the intake together never duplicate or reorder inputs. -/
theorem original_order (c : Contract) (now left : Nat) (requests : List Request) :
    (admit c now left requests).1.Sublist requests := by
  obtain ⟨waiting, eq, _⟩ := first_waiter charge left (requests.filter (eligible c now))
  have sub := List.filter_sublist (p := eligible c now) (l := requests)
  rw [← eq] at sub
  exact (List.sublist_append_left _ _).trans sub

/-- The number of results is bounded by the number of inputs. -/
theorem bounded_output (c : Contract) (now left : Nat) (requests : List Request) :
    (admit c now left requests).1.length ≤ requests.length :=
  (original_order c now left requests).length_le

/-- Passing the checks is sufficient as well as necessary when there
is no earlier request in the queue. -/
theorem single_iff (c : Contract) (now left : Nat) (q : Request) :
    (admit c now left [q]).1 = [q] ↔
      eligible c now q = true ∧ charge q ≤ left := by
  by_cases h : eligible c now q = true
  · by_cases enough : charge q ≤ left <;> simp [admit, h, take, enough]
  · simp [admit, h, take]

/-- Even an arbitrary revision to the approved rules between batches
cannot replenish a *shared* allowance. The host passes on the balance. -/
theorem revision_preserves_limit (before after : Contract) (t u left : Nat)
    (xs ys : List Request) :
    let first := admit before t left xs
    let second := admit after u first.2 ys
    (first.1.map charge).sum + (second.1.map charge).sum ≤ left :=
  shared_limit charge left (xs.filter (eligible before t)) (ys.filter (eligible after u))

end Foundation
