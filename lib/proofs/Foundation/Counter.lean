-- SPDX-License-Identifier: MPL-2.0

import Foundation.Rate

/- Two ways to describe the same observation. A collector has two consecutive
   frames of one instrument. The Engine has two consecutive journal entries.
   This identifies exactly when the two ways of computing a rate agree.
   The collector must establish identity and adjacency independently. -/
namespace Counter

def pair (before after : Option Nat) (elapsed gap : Nat) : Option Nat := do
  let a ← before
  let b ← after
  if a ≤ b ∧ 0 < elapsed ∧ elapsed < gap then
    let result := Rate.rounded (b - a) elapsed
    if result < 2^64 then some result else none
  else none

def entries (source event start : Nat) (before after : Option Nat)
    (elapsed : Nat) : List (Option Rate.Point) :=
  [before.map fun n => ⟨source, start, n, event, none⟩,
   after.map fun n => ⟨source, start + elapsed, n, event + 1, some event⟩]

/-- The clock origin, instrument identity and journal position can all vary.
    Missing inputs, resets and unrepresentable outputs also agree. -/
theorem sameAnswer (source event start : Nat) (before after : Option Nat)
    (elapsed gap : Nat) :
    Rate.rate gap (entries source event start before after elapsed) =
      pair before after elapsed gap := by
  cases before <;> cases after <;>
    simp [entries, Rate.rate, Rate.scan, Rate.continuous, pair]
  split
  · simp_all
    omega
  · rename_i h
    simp at h
    simp_all
    intro ordered positive soon
    exact False.elim (Nat.not_lt_of_le ordered (h positive soon))

/-- Removing an observation cannot produce even a zero rate. -/
theorem missing (value : Option Nat) (elapsed gap : Nat) :
    pair none value elapsed gap = none ∧ pair value none elapsed gap = none := by
  cases value <;> simp [pair]

/-- Independent permission to read a source cannot be replaced by
    making a rate over that source visible. -/
def compatible (sourceSensitive rateSensitive : Bool) : Bool :=
  !sourceSensitive || rateSensitive

theorem noDowngrade (s r : Bool) (allowed : compatible s r = true)
    (publicRate : r = false) : s = false := by
  simp [compatible, publicRate] at allowed
  exact allowed

/-- Absence is allowed only when the field is optional and the declared
    interval itself is valid. A present zero must still satisfy the bounds. -/
def accepts (low high : Nat) (optional : Bool) (value : Option Nat) : Bool :=
  decide (low ≤ high) && match value with
  | none => optional
  | some n => decide (low ≤ n ∧ n ≤ high)

theorem absent (low high : Nat) (optional : Bool) :
    accepts low high optional none = true ↔ low ≤ high ∧ optional = true := by
  simp [accepts]

theorem present (low high n : Nat) (optional : Bool) :
    accepts low high optional (some n) = true ↔ low ≤ n ∧ n ≤ high := by
  simp [accepts]
  omega

/-- The ordinary decision covers the report, its schema and the terms
    that explain the selected field. The extra grant is field-specific. -/
def disclose (ordinary sensitive extra : Bool) : Bool :=
  ordinary && (!sensitive || extra)

def live (ordinary sensitive extra current : Bool) (gap : Nat)
    (samples : List (Option Rate.Point)) : Option Nat :=
  if disclose ordinary sensitive extra && current then Rate.rate gap samples else none

theorem requiresSource {ordinary sensitive extra current : Bool} {gap result : Nat}
    {samples : List (Option Rate.Point)}
    (answer : live ordinary sensitive extra current gap samples = some result) :
    ordinary = true ∧ (sensitive = true → extra = true) ∧ current = true ∧
    Rate.rate gap samples = some result := by
  cases ordinary <;> cases sensitive <;> cases extra <;> cases current <;>
    simp_all [live, disclose]

/-- A reader barred from the count cannot distinguish two histories
    through this rate query, including when only one report is current. -/
theorem privateHistories (ordinary sensitive extra a b : Bool) (gap : Nat)
    (left right : List (Option Rate.Point))
    (hidden : disclose ordinary sensitive extra = false) :
    live ordinary sensitive extra a gap left = live ordinary sensitive extra b gap right := by
  simp [live, hidden]

end Counter
