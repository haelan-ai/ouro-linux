-- SPDX-License-Identifier: MPL-2.0

import Split

/- An installation starts with a single durable format. A release can
   change its view and its grants. Only the trusted checkpoint selects
   the data. A change of executable cannot select an earlier checkpoint. -/
namespace Rollback

-- Opaque identities stand for exact immutable objects. A reply names
-- the original admission object, even after a later boot reuses its ID.
inductive Origin where
  | observation | answer (change : Nat)
  deriving DecidableEq

structure Row where
  origin : Origin
  value : Nat
  deriving DecidableEq

structure Write where
  id : Nat
  row : Option Row
  deriving DecidableEq

-- A deletion is a write of none. A history is oldest first.
def applyAt (id : Nat) (prior : Option Row) (w : Write) : Option Row :=
  if w.id = id then w.row else prior

def latest (xs : List Write) (id : Nat) := xs.foldl (applyAt id) none

structure Checkpoint where
  contract : Nat
  changes : List Write
  deriving DecidableEq

structure Reader where
  contract : Nat
  separate : Bool
  mayRead : Bool

-- The boundary is the last complete, externally pinned checkpoint.
-- Equality with the pin models identity of the entire authenticated
-- object, including the history head, declarations and origin index.
def recover (reader : Reader) (pin offered : Checkpoint) (intact empty : Bool) :=
  if intact && empty && offered == pin && reader.contract == offered.contract then
    some offered
  else none

def advance (pin : Checkpoint) (writes : List Write) : Checkpoint :=
  { pin with changes := pin.changes ++ writes }

theorem acceptance (reader : Reader) (pin offered opened : Checkpoint) (intact empty : Bool) :
    recover reader pin offered intact empty = some opened ↔
    intact = true ∧ empty = true ∧ offered = pin ∧ reader.contract = pin.contract ∧ opened = pin := by
  simp [recover]
  grind

theorem staleRefused (reader : Reader) (pin older : Checkpoint) (h : older ≠ pin) :
    recover reader pin older true true = none := by
  simp [recover, h]

theorem noOverwrite (reader : Reader) (pin offered : Checkpoint) (intact : Bool) :
    recover reader pin offered intact false = none := by simp [recover]

-- A transition has no effect on the logical history. Writes between
-- transitions are applied once, regardless of the reader's layout.
theorem upgradeRollback (a b : Reader) (pin : Checkpoint) (writes : List Write)
    (ha : a.contract = pin.contract) (hb : b.contract = pin.contract) :
    (do
      let trial ← recover b pin pin true true
      let newest := advance trial writes
      recover a newest newest true true) = some (advance pin writes) := by
  simp [recover, advance, ha, hb]

theorem originalPrefix (pin : Checkpoint) (writes : List Write) :
    (advance pin writes).changes.take pin.changes.length = pin.changes := by
  simp [advance]

theorem keepsLatest (pin : Checkpoint) (writes : List Write) (id : Nat) :
    latest (advance pin writes).changes id =
      writes.foldl (applyAt id) (latest pin.changes id) := by
  simp [latest, advance, List.foldl_append]

theorem untouched (xs : List Write) (id : Nat) (value : Option Row)
    (other : ∀ w ∈ xs, w.id ≠ id) :
    xs.foldl (applyAt id) value = value := by
  induction xs with
  | nil => rfl
  | cons w xs ih =>
    have ne := other w (by simp)
    simpa [applyAt, ne] using ih (fun v mem => other v (by simp [mem]))

-- Includes both removal and replacement, with any amount of unrelated work.
theorem lastWrite (xs ys : List Write) (id : Nat) (value : Option Row)
    (last : ∀ w ∈ ys, w.id ≠ id) :
    latest (xs ++ (⟨id, value⟩ :: ys)) id = value := by
  simp only [latest, List.foldl_append, List.foldl_cons]
  simpa [applyAt] using untouched ys id value last

def restart (pin : Checkpoint) : List (Reader × List Write) → Option Checkpoint
  | [] => some pin
  | (reader, writes) :: tail => do
    let opened ← recover reader pin pin true true
    restart (advance opened writes) tail

-- Any finite succession of compatible readers, including the same
-- release returning many times, retains every intervening write.
theorem succession (pin : Checkpoint) (path : List (Reader × List Write))
    (compatible : ∀ p ∈ path, p.1.contract = pin.contract) :
    restart pin path = some (advance pin (path.flatMap Prod.snd)) := by
  induction path generalizing pin with
  | nil => simp [restart, advance]
  | cons item tail ih =>
    obtain ⟨r, ws⟩ := item
    have eq : r.contract = pin.contract := compatible (r, ws) (by simp)
    have more := ih (advance pin ws) (fun p mem => compatible p (by simp [mem]))
    simpa [restart, recover, eq, advance] using more

inductive Display where
  | mixed | observation | result
  deriving DecidableEq

def present (reader : Reader) (r : Row) : Display × Row :=
  if !reader.separate then (.mixed, r)
  else match r.origin with
    | .observation => (.observation, r)
    | .answer _ => (.result, r)

def read (reader : Reader) (pin : Checkpoint) (id : Nat) :=
  if reader.mayRead then (latest pin.changes id).map (present reader) else none

theorem sameCause (reader : Reader) (pin : Checkpoint) (id : Nat) :
    (read reader pin id).map Prod.snd =
      if reader.mayRead then latest pin.changes id else none := by
  cases h : reader.mayRead <;> cases e : latest pin.changes id <;> simp [read, h, e]
  rename_i r
  cases r with | mk why _ => cases why <;> cases h : reader.separate <;> simp [present, h]

-- Combine the transition and presentation results. A reader's current
-- grants decide whether it sees the last surviving row and its cause.
theorem afterSuccession (pin : Checkpoint) (path : List (Reader × List Write))
    (compatible : ∀ p ∈ path, p.1.contract = pin.contract) (reader : Reader) (id : Nat) :
    ((restart pin path).bind (fun last => read reader last id)).map Prod.snd =
      if reader.mayRead then
        (path.flatMap Prod.snd).foldl (applyAt id) (latest pin.changes id)
      else none := by
  rw [succession pin path compatible]
  simp only [Option.bind_some, sameCause, keepsLatest]

theorem revoked (reader : Reader) (pin : Checkpoint) (id : Nat)
    (denied : reader.mayRead = false) : read reader pin id = none := by
  simp [read, denied]

-- The first connection ended. No persisted row can act on behalf of
-- its old caller, including a reply still reporting a running phase.
theorem noRevival (r : Requests.Request) (later : List Requests.Event)
    (time writer : Nat) (allowed : Bool) :
    Requests.authority r (Requests.follow r .closed later) time writer allowed = none := by
  rw [Requests.stays_closed]
  simp [Requests.authority]

-- Rewinding the data together with the executable resurrects a deletion.
theorem rewindLosesDeletion :
    let made : Write := ⟨7, some ⟨.answer 1, 9⟩⟩
    let gone : Write := ⟨7, none⟩
    latest [made] 7 ≠ latest [made, gone] 7 := by decide +kernel

end Rollback

#print axioms Rollback.acceptance
#print axioms Rollback.staleRefused
#print axioms Rollback.noOverwrite
#print axioms Rollback.upgradeRollback
#print axioms Rollback.originalPrefix
#print axioms Rollback.keepsLatest
#print axioms Rollback.untouched
#print axioms Rollback.lastWrite
#print axioms Rollback.succession
#print axioms Rollback.sameCause
#print axioms Rollback.afterSuccession
#print axioms Rollback.revoked
#print axioms Rollback.noRevival
#print axioms Rollback.rewindLosesDeletion
