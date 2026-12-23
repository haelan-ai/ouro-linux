-- SPDX-License-Identifier: MPL-2.0

import Foundation.Investigation

namespace Purpose.Investigation.DNS

-- The resolver and the wide route are fixed. A recommendation adds
-- one host exception via A (false) or B (true). A bit in "works" says
-- that the resolver answers on this path. "accepts" is the lab's intent.
structure Network where
  works : Nat
  accepts : Nat

def suitable (n : Network) (b : Bool) :=
  n.works.testBit b.toNat && n.accepts.testBit b.toNat

def feasible (n : Network) := suitable n false || suitable n true

/-- Decide whether a single policy can cover the two possibilities.
    Its input is the report, never the index of the actual network. -/
def possible {R : Type} [DecidableEq R] (x y : Network) (read : Network → R) :=
  decide (∃ a b : Bool, suitable x a = true ∧ suitable y b = true ∧
    (read x = read y → a = b))

theorem policy {R : Type} [DecidableEq R] (x y : Network) (read : Network → R) :
    possible x y read = true ↔
    Can (fun b => read (pair x y b)) (fun b a => suitable (pair x y b) a = true) := by
  rw [two x y read (fun n a => suitable n a = true), possible, decide_eq_true_eq]

def read (paths instructions : Bool) (n : Network) :=
  (if paths then some n.works else none, if instructions then some n.accepts else none)

end Purpose.Investigation.DNS
