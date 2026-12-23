-- SPDX-License-Identifier: MPL-2.0

/- A reading can be absent. Observing zero events and having no basis
   for a rate are different answers. Times here are monotonic nanoseconds.
   The caller decides which observations have the same identity. -/
namespace Rates

def scale : Nat := 1000000000

def rate (previous current : Option Nat) (elapsed gap : Nat) : Option Nat := do
  let before ← previous
  let after ← current
  if before ≤ after ∧ 0 < elapsed ∧ elapsed < gap then
    let rounded := ((after - before) * scale + elapsed / 2) / elapsed
    if rounded < 2^64 then some rounded else none
  else none

theorem justified {p c t gap r : Nat} (h : rate (some p) (some c) t gap = some r) :
    p ≤ c ∧ 0 < t ∧ t < gap ∧ r < 2^64 := by
  simp [rate] at h
  obtain ⟨⟨le, pos, soon⟩, lt, rfl⟩ := h
  exact ⟨le, pos, soon, lt⟩

theorem missing (v : Option Nat) (t gap : Nat) :
    rate none v t gap = none ∧ rate v none t gap = none := by
  cases v <;> simp [rate]

theorem reset (p c t gap : Nat) (h : c < p) :
    rate (some p) (some c) t gap = none := by
  simp [rate, Nat.not_le.mpr h]

theorem gapBreaksContinuity (p c t gap : Nat) (h : gap ≤ t) :
    rate (some p) (some c) t gap = none := by
  simp [rate, Nat.not_lt.mpr h]

theorem measuredSilence (n t gap : Nat) (positive : 0 < t) (soon : t < gap) :
    rate (some n) (some n) t gap = some 0 := by
  have h : t / 2 < t := by omega
  simp [rate, positive, soon, Nat.div_eq_of_lt h]

end Rates
