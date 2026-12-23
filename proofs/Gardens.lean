-- SPDX-License-Identifier: MPL-2.0

import Reserve

/-! Synthetic examples. One unit is 10 mL above a chosen floor.
Intervals have no assigned real-world duration. -/

open Reserve

namespace Orchids

def small : Store := ⟨0, 12, 4, 100⟩
def large : Store := ⟨0, 36, 6, 100⟩

/-- A slower loss and a shorter interval can occur together. -/
theorem earlier_visit :
    small.rate < large.rate ∧
    (∃ dose, covers small 3 dose) ∧ ¬ (∃ dose, covers small 4 dose) ∧
    (∃ dose, covers large 6 dose) ∧ ¬ (∃ dose, covers large 7 dose) := by
  simp only [interval_iff small _ (by decide) (by decide),
    interval_iff large _ (by decide) (by decide)]
  decide +kernel

end Orchids

namespace Sunflowers

-- Both arrangements have room for 900 mL above the protected level.
-- One already has 400 mL above it. Both lose 100 mL per interval.
def first : Store := ⟨40, 90, 10, 100⟩
def second : Store := ⟨0, 90, 10, 100⟩
def vases := [first, second]

theorem equal_split :
    supports 5 vases [50,50] ∧ ¬ supports 6 vases [50,50] := by
  simp [vases, supports, covers, first, second]

theorem together :
    plan vases 7 = [30,70] ∧ supports 7 vases [30,70] ∧
    ([30,70] : List Nat).sum = 100 ∧
    ∀ t, 7 < t → ¬ ∃ doses, supports t vases doses ∧ doses.sum ≤ 100 := by
  refine ⟨by decide +kernel, ?_, by decide +kernel, ?_⟩
  · simp [vases, supports, covers, first, second]
  · intro t later
    apply no_later_plan vases 8 t 100 later
    simp [possible, plan, minimum, vases, first, second]

end Sunflowers
