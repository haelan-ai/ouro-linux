-- SPDX-License-Identifier: MPL-2.0

/- A decision can take effect before the record of it reaches a reader.
   Keep the admitted sequence as a specification. The running stream
   stores only the last number and the one undelivered entry.
   A successful write means the local reader can see that exact entry.
   Process loss and writers that acknowledge an unsuccessful write are
   outside this model. -/
namespace Publication

structure Entry (E : Type) where
  number : Nat
  evidence : E

structure Stream (E : Type) where
  last : Nat := 0
  waiting : Option (Entry E) := none
  admitted : List (Entry E) := []
  visible : List (Entry E) := []

variable {E : Type}

def limit : Nat := 2 ^ 64 - 1

/-- A refusal consumes a number. An occupied or exhausted stream never
    gets as far as deciding the next change. -/
def decide (s : Stream E) (change : Option E) : Stream E :=
  if s.waiting.isSome || s.last == limit then s else
    let next := change.map (fun e => (⟨s.last + 1, e⟩ : Entry E))
    { s with last := s.last + 1, waiting := next, admitted := s.admitted ++ next.toList }

def publish (s : Stream E) (success : Bool) : Stream E :=
  if success then { s with visible := s.visible ++ s.waiting.toList, waiting := none }
  else s

inductive Event (E : Type) where
  | decision (change : Option E)
  | delivery (success : Bool)

def step (s : Stream E) : Event E → Stream E
  | .decision c => decide s c
  | .delivery ok => publish s ok

/-- Even a change with different evidence cannot pass a waiting entry. -/
theorem blocked (s : Stream E) (e : Entry E) (c : Option E) (h : s.waiting = some e) :
    decide s c = s := by simp [decide, h]

theorem exhausted (s : Stream E) (c : Option E) (h : s.last = limit) :
    decide s c = s := by simp [decide, h]

theorem failed_write (s : Stream E) : publish s false = s := rfl

theorem once (s : Stream E) (again : Bool) :
    publish (publish s true) again = publish s true := by
  cases again <;> simp [publish]

theorem no_new_admission (s : Stream E) (ok : Bool) :
    (publish s ok).admitted = s.admitted := by cases ok <;> rfl

/-- When deferred work belongs to an entry, only the acknowledgment of
    that entry may release it. A repeated success cannot release it twice. -/
def released (s : Stream E) (success : Bool) : Option (Entry E) :=
  if success then s.waiting else none

theorem exactRelease (s : Stream E) (success : Bool) (entry : Entry E) :
    released s success = some entry ↔ success = true ∧ s.waiting = some entry := by
  cases success <;> simp [released]

theorem spent (s : Stream E) (again : Bool) :
    released (publish s true) again = none := by
  cases again <;> rfl

/-- Equality of complete entries preserves the original evidence as well
    as the order. No admitted entry can vanish into a gap. -/
def Accounted (s : Stream E) : Prop :=
  s.admitted = s.visible ++ s.waiting.toList

theorem preserves (s : Stream E) (event : Event E) (h : Accounted s) :
    Accounted (step s event) := by
  cases event with
  | delivery ok =>
    cases ok <;> simpa [Accounted, step, publish] using h
  | decision c =>
    cases hw : s.waiting with
    | some e => simpa [step, blocked s e c hw] using h
    | none =>
      have same : s.admitted = s.visible := by simpa [Accounted, hw] using h
      by_cases full : s.last = limit
      · simpa [step, exhausted s c full] using h
      · simp [Accounted, step, decide, hw, full, same]

theorem through (events : List (Event E)) (s : Stream E) (h : Accounted s) :
    Accounted (events.foldl step s) := by
  induction events generalizing s with
  | nil => exact h
  | cons ev rest ih => exact ih (step s ev) (preserves s ev h)

theorem from_start (events : List (Event E)) :
    Accounted (events.foldl step {}) := through events {} rfl

end Publication
