-- SPDX-License-Identifier: MPL-2.0

import Ring.Projection

/- A visitor opens a watch on a greenhouse. The list of trays can arrive
   in pieces. A pause between pieces tells the visitor nothing about how
   many trays are left. Only the sender can mark the end of the list.

   The source has already decided what to disclose. The receiver checks
   scope and message order. A row and a live event can have different
   representations, for example a reading and the loss of that reading. -/
namespace Watch

variable {Row Change : Type}

structure Scope (Row Change : Type) where
  row : Row → Bool
  change : Change → Bool

inductive Phase (Row : Type) where
  -- Even an empty first part starts a multipart snapshot.
  | opening (saved : Option (List Row))
  | live
  | closed

inductive Frame (Row Change : Type) where
  | whole (rows : List Row)
  | part (rows : List Row) (last : Bool)
  | change (event : Change)
  | timeout
  | interrupted

inductive Reply (Row Change : Type) where
  -- Buffered is an internal step. It hands no rows to the reader.
  | buffered
  | snapshot (rows : List Row)
  | change (event : Change)
  | timeout
  | failed

def start : Phase Row := .opening none

def step (scope : Scope Row Change) :
    Phase Row → Frame Row Change → Phase Row × Reply Row Change
  | .closed, _ => (.closed, .failed)
  | phase, .timeout => (phase, .timeout)
  | .opening none, .whole rows =>
    if rows.all scope.row then (.live, .snapshot rows) else (.closed, .failed)
  | .opening saved, .part rows last =>
    let joined := saved.getD [] ++ rows
    if rows.all scope.row then
      if last then (.live, .snapshot joined) else (.opening (some joined), .buffered)
    else (.closed, .failed)
  | .live, .change event =>
    if scope.change event then (.live, .change event) else (.closed, .failed)
  | _, _ => (.closed, .failed)

def run (scope : Scope Row Change) (phase : Phase Row) :
    List (Frame Row Change) → Phase Row × List (Reply Row Change)
  | [] => (phase, [])
  | frame :: rest =>
    let (next, reply) := step scope phase frame
    let (final, later) := run scope next rest
    (final, reply :: later)

variable (scope : Scope Row Change)

-- Start with no saved rows, even if a previous watch ended mid-snapshot.
theorem fresh (rows : List Row) (ok : rows.all scope.row) :
    step scope start (.whole rows) = (.live, .snapshot rows) := by
  simp [step, start, ok]

theorem withheld (saved : Option (List Row)) (rows : List Row) (ok : rows.all scope.row) :
    step scope (.opening saved) (.part rows false) =
      (.opening (some (saved.getD [] ++ rows)), .buffered) := by
  simp [step, ok]

-- A timeout leaves both the pending rows and all future answers intact.
theorem retry (phase : Phase Row) (openWatch : phase ≠ .closed)
    (rest : List (Frame Row Change)) :
    run scope phase (.timeout :: rest) =
      ((run scope phase rest).1, .timeout :: (run scope phase rest).2) := by
  cases phase <;> simp [run, step] at *

-- For any partition of the opening rows the sole snapshot is their
-- concatenation in delivery order. A single final part also works.
theorem complete (saved : Option (List Row)) (parts : List (List Row)) (last : List Row)
    (ok : ∀ rows ∈ parts, rows.all scope.row) (endOk : last.all scope.row) :
    run scope (.opening saved) (parts.map (fun rows => .part rows false) ++ [.part last true]) =
      (.live, parts.map (fun _ => .buffered) ++
        [.snapshot (saved.getD [] ++ parts.flatten ++ last)]) := by
  induction parts generalizing saved with
  | nil => simp [run, step, endOk]
  | cons rows parts ih =>
    have rest := ih (some (saved.getD [] ++ rows)) (fun r hr => ok r (by simp [hr]))
    rw [List.map_cons, List.cons_append, run, withheld scope saved rows (ok rows (by simp))]
    simp [rest]

-- Once live, all changes the source delivers within the subscription
-- pass through in the supplied order, including successive changes to
-- the same record. The sender determines which changes are available.
theorem ordered (events : List Change) (ok : ∀ event ∈ events, scope.change event) :
    run scope .live (events.map Frame.change) = (.live, events.map Reply.change) := by
  induction events with
  | nil => rfl
  | cons event events ih =>
    have rest := ih (fun e he => ok e (by simp [he]))
    simp [run, step, ok event (by simp), rest]

theorem onlyLive (phase : Phase Row) (frame : Frame Row Change) (event : Change)
    (sent : (step scope phase frame).2 = .change event) :
    phase = .live ∧ frame = .change event ∧ scope.change event := by
  cases phase with
  | opening saved => cases saved <;> cases frame <;> grind [step]
  | live | closed => cases frame <;> grind [step]

-- The protocol allows a whole snapshot only at the start. An empty
-- saved part counts as a part. A timeout is legal until closure.
def accepts (phase : Phase Row) : Frame Row Change → Prop
  | .whole rows => phase = start ∧ rows.all scope.row
  | .part rows _ => phase ≠ .live ∧ phase ≠ .closed ∧ rows.all scope.row
  | .change event => phase = .live ∧ scope.change event
  | .timeout => phase ≠ .closed
  | .interrupted => False

theorem protocol (phase : Phase Row) (frame : Frame Row Change) :
    (step scope phase frame).2 = .failed ↔ ¬accepts scope phase frame := by
  cases phase with
  | opening saved => cases saved <;> cases frame <;> grind [step, accepts, start]
  | live | closed => cases frame <;> grind [step, accepts, start]

-- No error response can leave saved rows or resume the old watch.
theorem terminal (phase : Phase Row) (frame : Frame Row Change)
    (failed : (step scope phase frame).2 = .failed) (rest : List (Frame Row Change)) :
    (step scope phase frame).1 = .closed ∧
    run scope (step scope phase frame).1 rest = (.closed, rest.map (fun _ => .failed)) := by
  have stopped : (step scope phase frame).1 = .closed := by
    cases phase with
    | opening saved => cases saved <;> cases frame <;> grind [step]
    | live | closed => cases frame <;> grind [step]
  rw [stopped]
  induction rest with
  | nil => exact ⟨rfl, rfl⟩
  | cons frame rest ih => simp [run, step, ih.2]

private def retains (scope : Scope Row Change) : Phase Row → Prop
  | .opening (some rows) => rows.all scope.row
  | _ => True

def withinScope (scope : Scope Row Change) : Reply Row Change → Prop
  | .snapshot rows => rows.all scope.row
  | .change event => scope.change event
  | _ => True

private theorem checked (phase : Phase Row) (frame : Frame Row Change)
    (safe : retains scope phase) :
    retains scope (step scope phase frame).1 ∧ withinScope scope (step scope phase frame).2 := by
  cases phase with
  | opening saved => cases saved <;> cases frame <;> grind [step, retains, withinScope]
  | live | closed => cases frame <;> grind [step, retains, withinScope]

-- An out-of-scope row cannot be smuggled into the final snapshot by
-- putting it in an earlier part or pausing delivery.
theorem inScope (frames : List (Frame Row Change)) :
    ∀ reply ∈ (run scope start frames).2, withinScope scope reply := by
  suffices ∀ phase, retains scope phase →
      ∀ reply ∈ (run scope phase frames).2, withinScope scope reply from this start trivial
  induction frames with
  | nil => simp [run]
  | cons frame rest ih =>
    intro phase safe
    have both := checked scope phase frame safe
    simpa [run] using And.intro both.2 (ih _ both.1)

-- A watch receiving each distinct projection and a watch sampling just
-- the endpoints can agree on the final view while telling different
-- stories. This calculation concerns one address after disclosure.
open Projection
variable {α : Type} [DecidableEq α]

def deliver (old : Option α) (event : Difference α) : Option α :=
  receive old (some event)

theorem restored (initial : Option α) (views : List (Option α)) :
    some ((stream initial views).foldl deliver initial) = (initial :: views).getLast? := by
  induction views generalizing initial with
  | nil => rfl
  | cons next rest ih =>
    have one : (difference initial next).toList.foldl deliver initial = next := by
      have recover := reconstruct initial next
      cases h : difference initial next <;> rw [h] at recover <;> exact recover
    rw [stream, List.foldl_append, one, ih]
    simp

theorem roundTrip (value : α) :
    stream (some value) [none, some value] = [.lost, .appeared value] ∧
    difference (some value) (some value) = none :=
  ⟨rfl, (silent _ _).mpr rfl⟩

namespace Conditions

/- A whole-store watch can finish its rows while reports about the
   greenhouse are still on their way. The sender counts the conditions
   disclosed with those rows. This model checks delivery against that
   count. It assumes the sender counted the correct reports. -/
inductive Progress where
  | remaining (count : Nat)
  | unknown
  | closed

inductive Message where
  | condition
  | change
  | timeout
  | disconnected
  deriving DecidableEq

def afterRows : Option Nat → Progress
  | some n => .remaining n
  | none => .unknown

def ready (state : Progress) : Prop := state = .remaining 0

def advance : Progress → Message → Progress
  | _, .disconnected => .closed
  | .remaining (n + 1), .condition => .remaining n
  | .remaining (_ + 1), .change => .closed
  | state, _ => state

theorem retry (state : Progress) : advance state .timeout = state := by
  cases state <;> rfl

theorem terminal (rest : List Message) : rest.foldl advance .closed = .closed := by
  induction rest with
  | nil => rfl
  | cons message rest ih => cases message <;> exact ih

theorem disconnected (state : Progress) (rest : List Message) :
    (Message.disconnected :: rest).foldl advance state = .closed :=
  terminal rest

-- Once a live change interrupts the opening, later conditions cannot
-- repair it. A disconnection also requires a fresh watch.
theorem fault (n : Nat) (message : Message) (rest : List Message)
    (bad : message = .change ∨ message = .disconnected) :
    (message :: rest).foldl advance (.remaining (n + 1)) = .closed := by
  rcases bad with rfl | rfl <;> exact terminal rest

-- Fewer conditions than promised can never produce a complete opening,
-- even if the intervening messages include faults.
theorem withheld (n : Nat) (messages : List Message)
    (short : messages.count .condition < n) :
    ¬ready (messages.foldl advance (afterRows (some n))) := by
  induction messages generalizing n with
  | nil => simp [afterRows, ready]; omega
  | cons message rest ih =>
    cases n with
    | zero => omega
    | succ n =>
      cases message with
      | condition =>
        exact ih n (by simpa using short)
      | timeout => exact ih (n + 1) (by simpa using short)
      | change | disconnected => simp [afterRows, ready, advance, terminal]

-- A known count of zero is immediately complete. Each condition spends
-- one place in the opening. Timeouts spend none.
theorem complete (n : Nat) (messages : List Message)
    (only : ∀ m ∈ messages, m = .condition ∨ m = .timeout)
    (all : messages.count .condition = n) :
    ready (messages.foldl advance (afterRows (some n))) := by
  subst n
  induction messages with
  | nil => rfl
  | cons message rest ih =>
    have done := ih (fun m hm => only m (by simp [hm]))
    rcases only message (by simp) with rfl | rfl <;> simpa [afterRows, advance] using done

-- A legacy sender may keep sending live data. Receiving any number of
-- messages cannot supply the missing boundary.
theorem legacy (messages : List Message) :
    ¬ready (messages.foldl advance (afterRows none)) := by
  induction messages with
  | nil => simp [afterRows, ready]
  | cons message rest ih =>
    cases message with
    | disconnected => simp [afterRows, advance, terminal, ready]
    | _ => exact ih

end Conditions

end Watch
