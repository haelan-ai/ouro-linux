-- SPDX-License-Identifier: MPL-2.0

/-! The one-step response used in the reservoir trial, conditional
on a full dose being available whenever the reading is below target.
The physical capacity is at least the upper target, so clipping cannot
change whether a reading that stays within the target is in range. -/

namespace Response

def update (low dose level loss : Nat) : Nat :=
  let seen := level - loss
  if seen < low then seen + dose else seen

/-- An exact bound on what one intervention per observation can handle.
A dose must also fit in the band when a reading is just below target.
Losses are bounded by the lower target to exclude emptying the reservoir
and losing information to saturation. -/
theorem keeps_range_iff (low high dose worst : Nat)
    (band : low ≤ high) (fits : dose ≤ high - low + 1) (bounded : worst ≤ low) :
    (∀ level loss, low ≤ level → level ≤ high → loss ≤ worst →
      low ≤ update low dose level loss ∧ update low dose level loss ≤ high)
      ↔ worst ≤ dose := by
  constructor
  · intro safe
    have lower := (safe low worst (by omega) band (by omega)).1
    simp only [update] at lower
    split at lower <;> omega
  · intro covers level loss above below limit
    simp only [update]
    split <;> omega

end Response
