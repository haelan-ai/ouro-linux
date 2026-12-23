-- SPDX-License-Identifier: MPL-2.0

/-!
A live decision sees a single preceding state. It may install a complete
candidate, or leave the state alone and record a refusal. A host can keep
one receipt per row. Another may keep one for the whole application.
Receipt counts do not confer permission or determine the installed value.
-/
namespace Live

structure Receipt where
  first : Nat
  last : Nat
  accepted : Bool
  deriving DecidableEq, Repr

structure System (α : Type) where
  value : α
  position : Nat := 0
  -- Newest decision first. Older entries are logically unchanged.
  history : List Receipt := []

variable {α : Type}

def fits (s : System α) (width limit : Nat) : Prop :=
  0 < width ∧ s.position + width ≤ limit

instance (s : System α) (width limit : Nat) : Decidable (fits s width limit) :=
  inferInstanceAs (Decidable (0 < width ∧ s.position + width ≤ limit))

def submit (s : System α) (judge : α → Option α) (width limit : Nat) : System α :=
  if fits s width limit then
    let candidate := judge s.value
    let receipt := Receipt.mk (s.position + 1) (s.position + width) candidate.isSome
    ⟨candidate.getD s.value, receipt.last, receipt :: s.history⟩
  else s

-- Sequence exhaustion leaves both the history and the values unchanged.
theorem exhausted (s : System α) (judge : α → Option α) (w limit : Nat)
    (h : ¬ fits s w limit) : submit s judge w limit = s := by
  simp [submit, h]

theorem refusal (s : System α) (judge : α → Option α) (w limit : Nat)
    (no : judge s.value = none) : (submit s judge w limit).value = s.value := by
  simp [submit, no]
  split <;> rfl

-- Every decision has a contiguous interval disjoint from its predecessor.
-- This also establishes which preceding state the receipt describes.
theorem receipt (s : System α) (judge : α → Option α) (w limit : Nat)
    (room : fits s w limit) :
    let t := submit s judge w limit
    s.position < t.position ∧ t.position ≤ limit ∧
    t.history = ⟨s.position+1, t.position, (judge s.value).isSome⟩ :: s.history := by
  simp [submit, room]
  exact room

-- Supply different evidence or encodings. Agreement on the decision for
-- this input suffices. Neither system can consult a future state.
theorem agree (a b : System α) (f g : α → Option α) (i j m n : Nat)
    (same : a.value = b.value) (decision : f a.value = g b.value)
    (left : fits a i m) (right : fits b j n) :
    (submit a f i m).value = (submit b g j n).value := by
  simp only [submit, left, right, ↓reduceIte]
  rw [decision, same]

-- Lifting one decision through a list rules out a disagreement after
-- an arbitrary number of successful and refused attempts.
def run (s : System α) (work : List (α → Option α)) (width limit : Nat) : System α :=
  work.foldl (fun current judge => submit current judge width limit) s

theorem replay (work : List (α → Option α)) (a b : System α) (i j m n : Nat)
    (same : a.value = b.value) (iw : 0 < i) (jw : 0 < j)
    (left : a.position + work.length * i ≤ m)
    (right : b.position + work.length * j ≤ n) :
    (run a work i m).value = (run b work j n).value := by
  induction work generalizing a b with
  | nil => exact same
  | cons f rest ih =>
    simp only [List.length_cons, Nat.add_mul, Nat.one_mul] at left right
    have l : fits a i m := ⟨iw, by omega⟩
    have r : fits b j n := ⟨jw, by omega⟩
    apply ih (submit a f i m) (submit b f j n)
    · exact agree a b f f i j m n same (congrArg f same) l r
    · simp only [submit, ite_eq_left l]
      omega
    · simp only [submit, ite_eq_left r]
      omega

-- Check each destination against the prior state. Only a complete,
-- unambiguous set of changes can become a candidate.
structure Edit where
  key : Nat
  value : Nat
  allowed : Bool

def judge (edits : List Edit) (old : Nat → Nat) : Option (Nat → Nat) :=
  if !edits.isEmpty && decide (edits.map Edit.key).Nodup && edits.all Edit.allowed then
    some (fun key => ((edits.find? (fun e => e.key == key)).map Edit.value).getD (old key))
  else none

-- Unique destinations ensure that looking up any member of the batch
-- finds precisely the edit the reviewer approved at that address.
private theorem lookup (edits : List Edit) (e : Edit) (member : e ∈ edits)
    (unique : (edits.map Edit.key).Nodup) :
    edits.find? (fun item => item.key == e.key) = some e := by
  induction edits with
  | nil => simp at member
  | cons head tail ih =>
    simp only [List.map_cons, List.nodup_cons] at unique
    rcases List.mem_cons.mp member with same | later
    · subst head
      simp
    · have apart : head.key ≠ e.key := by
        intro h
        exact unique.1 (h.symm ▸ List.mem_map_of_mem later)
      simp [apart, ih later unique.2]

-- Success has two obligations. Install each approved value and preserve
-- every other value, including ones a reader could not see.
theorem complete (s : System (Nat → Nat)) (edits : List Edit) (w limit : Nat)
    (room : fits s w limit) (nonempty : edits.isEmpty = false)
    (unique : (edits.map Edit.key).Nodup) (allowed : edits.all Edit.allowed = true) :
    let next := (submit s (judge edits) w limit).value
    (∀ e ∈ edits, next e.key = e.value) ∧
    (∀ key ∉ edits.map Edit.key, next key = s.value key) := by
  simp only [submit, room, ↓reduceIte]
  constructor
  · intro e member
    simp [judge, nonempty, unique, allowed, lookup edits e member unique]
  · intro key absent
    have missing : edits.find? (fun e => e.key == key) = none := by
      apply List.find?_eq_none.mpr
      intro e member equal
      exact absent (List.mem_map.mpr ⟨e, member, eq_of_beq equal⟩)
    simp [judge, nonempty, unique, allowed, missing]

theorem deniedRow (s : System (Nat → Nat)) (edits : List Edit) (w limit : Nat)
    (e : Edit) (member : e ∈ edits) (bad : e.allowed = false) :
    (submit s (judge edits) w limit).value = s.value := by
  apply refusal
  have no : edits.all Edit.allowed = false := by
    cases h : edits.all Edit.allowed with
    | false => rfl
    | true => have yes := List.all_eq_true.mp h e member
              simp [bad] at yes
  simp [judge, no]

theorem duplicate (s : System (Nat → Nat)) (edits : List Edit) (w limit : Nat)
    (dup : ¬ (edits.map Edit.key).Nodup) :
    (submit s (judge edits) w limit).value = s.value := by
  apply refusal
  simp [judge, dup]

-- The host checks what an answer means. The Engine checks which answer
-- it was. The lookup returns none for a missing or withdrawn record.
def justified (read : α → Nat → Option Nat) (basis : List (Nat × Nat))
    (plan : α → Option α) (value : α) : Option α :=
  if basis.all (fun e => read value e.1 == some e.2) then plan value else none

theorem staleBasis (s : System α) (read : α → Nat → Option Nat) (basis : List (Nat × Nat))
    (plan : α → Option α) (w limit key version : Nat)
    (member : (key, version) ∈ basis) (changed : read s.value key ≠ some version) :
    (submit s (justified read basis plan) w limit).value = s.value := by
  apply refusal
  unfold justified
  split
  · next h =>
      have observed := List.all_eq_true.mp h _ member
      exact False.elim (changed (eq_of_beq observed))
  · rfl

-- A review can confirm the existing value. It has an accepted receipt
-- even though it does not edit the records or advance their revisions.
theorem confirmation (s : System α) (read : α → Nat → Option Nat)
    (basis : List (Nat × Nat)) (w limit : Nat) (room : fits s w limit)
    (current : basis.all (fun e => read s.value e.1 == some e.2) = true) :
    let t := submit s (justified read basis some) w limit
    t.value = s.value ∧ t.history = ⟨s.position+1, s.position+w, true⟩ :: s.history := by
  simp [submit, room, justified, current]

-- One review can invalidate another even when both were approved. The
-- first must actually change the evidence the second is relying on.
theorem competition (s : System α) (read : α → Nat → Option Nat)
    (first second : α → Option α) (basis : List (Nat × Nat))
    (i j limit key version : Nat) (winner : α)
    (room : fits s i limit) (committed : first s.value = some winner)
    (member : (key, version) ∈ basis) (changed : read winner key ≠ some version) :
    (submit (submit s first i limit) (justified read basis second) j limit).value = winner := by
  have h : (submit s first i limit).value = winner := by
    simp [submit, room, committed]
  rw [staleBasis _ read basis second j limit key version member (by rw [h]; exact changed)]
  exact h

end Live
