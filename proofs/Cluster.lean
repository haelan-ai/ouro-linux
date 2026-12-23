-- SPDX-License-Identifier: MPL-2.0

/-! Many nodes, no consensus: the cluster read through CALM. -/

/-! ## Piece 19: many nodes, no consensus

Generic, like `Building.lean`: any kind of record `α`. Each node holds
records. A node adds records only through its own intake (`write`). Nodes
share by sending what they hold (`send`). A schedule is any list of these:
messages may come in any order, more than once, or never.

There is no leader, no vote, no shared store. The questions:
- Does sharing ever lose a record or make one up?
- Do the nodes end up holding the same records?
- Which readings can a node act on at once, without asking anyone?

Answers here depend only on WHICH records a node holds, not their order
(`OrderBlind`). In the Lean ring, record ids come from arrival order, so
across nodes ids would have to be content hashes for this to hold. -/

namespace Cluster

variable {α : Type}

/-- Every record of `S` is in `T`. -/
def Sub (S T : List α) : Prop := ∀ a ∈ S, a ∈ T

/-- What each node holds, by node number. -/
abbrev Nodes (α : Type) := Nat → List α

/-- Change what one node holds. -/
def upd (c : Nodes α) (j : Nat) (v : List α) : Nodes α :=
  fun k => if k = j then v else c k

inductive Event (α : Type) where
  /-- Node `i`'s own intake admits record `a`. -/
  | write (i : Nat) (a : α)
  /-- Node `i` sends everything it holds to node `j`. -/
  | send (i j : Nat)

def apply (c : Nodes α) : Event α → Nodes α
  | .write i a => upd c i (c i ++ [a])
  | .send i j  => upd c j (c j ++ c i)

def run (c : Nodes α) (es : List (Event α)) : Nodes α := es.foldl apply c

/-! ### Sharing never loses a record and never makes one up -/

theorem apply_grows (c : Nodes α) (e : Event α) (k : Nat) : Sub (c k) (apply c e k) := by
  intro a ha
  cases e <;> simp only [apply, upd] <;> split <;> simp_all

/-- Whatever a node holds, it holds after any schedule. -/
theorem never_lost (c : Nodes α) (es : List (Event α)) (k : Nat) :
    Sub (c k) (run c es k) := by
  induction es generalizing c with
  | nil => intro a ha; exact ha
  | cons e es ih => intro a ha; exact ih (apply c e) a (apply_grows c e k a ha)

/-- Whatever a node holds was held by some node at the start, or some
node's intake wrote it. -/
theorem never_invented (c : Nodes α) (es : List (Event α)) (k : Nat) (a : α) :
    a ∈ run c es k → (∃ i, a ∈ c i) ∨ ∃ i, Event.write i a ∈ es := by
  induction es generalizing c k with
  | nil => intro h; exact .inl ⟨k, h⟩
  | cons e es ih =>
    intro h
    rcases ih (apply c e) k h with ⟨i, hi⟩ | ⟨i, hi⟩
    · cases e with
      | write i' a' =>
        simp only [apply, upd] at hi
        split at hi
        · simp only [List.mem_append, List.mem_singleton] at hi
          rcases hi with hi | rfl
          · exact .inl ⟨i', hi⟩
          · exact .inr ⟨i', by simp⟩
        · exact .inl ⟨i, hi⟩
      | send i' j =>
        simp only [apply, upd] at hi
        split at hi
        · simp only [List.mem_append] at hi
          rcases hi with hi | hi
          · exact .inl ⟨j, hi⟩
          · exact .inl ⟨i', hi⟩
        · exact .inl ⟨i, hi⟩
    · exact .inr ⟨i, by simp [hi]⟩

/-! ### The nodes end up the same -/

/-- Each of `from_` sends to `to_` (any order, repeats allowed). -/
def gather (from_ : List Nat) (to_ : Nat) : List (Event α) := from_.map (.send · to_)
/-- `from_` sends to each of `to_`. -/
def spread (from_ : Nat) (to_ : List Nat) : List (Event α) := to_.map (.send from_ ·)

theorem gather_delivers (c : Nodes α) (g : List Nat) (hub : Nat) :
    ∀ i ∈ g, Sub (c i) (run c (gather g hub) hub) := by
  induction g generalizing c with
  | nil => intro i hi; cases hi
  | cons i' g ih =>
    intro i hi a ha
    simp only [gather, List.map_cons, run, List.foldl_cons] at ih ⊢
    rcases List.mem_cons.mp hi with rfl | hi
    · apply never_lost
      simp [apply, upd, ha]
    · exact ih (apply c (.send i' hub)) i hi a (apply_grows c _ i a ha)

theorem spread_delivers (c : Nodes α) (hub : Nat) (s : List Nat) :
    ∀ j ∈ s, Sub (c hub) (run c (spread hub s) j) := by
  induction s generalizing c with
  | nil => intro j hj; cases hj
  | cons j' s ih =>
    intro j hj a ha
    simp only [spread, List.map_cons, run, List.foldl_cons] at ih ⊢
    rcases List.mem_cons.mp hj with rfl | hj
    · apply never_lost
      simp [apply, upd, ha]
    · exact ih (apply c (.send hub j')) j hj a (apply_grows c _ hub a ha)

/-- After whatever came before (`es`), let every node that holds anything
send to one node, in any order, and that node send to every node, in any
order. Then every node holds exactly the records some node held. Any node
can be the one in the middle; it decides nothing. -/
theorem converge (c : Nodes α) (es : List (Event α)) (g s : List Nat) (hub : Nat)
    (hcover : ∀ i a, a ∈ run c es i → i ∈ g) :
    ∀ k ∈ s, ∀ a,
      a ∈ run c (es ++ gather g hub ++ spread hub s) k ↔ ∃ i, a ∈ run c es i := by
  intro k hk a
  have hsplit : run c (es ++ gather g hub ++ spread hub s) =
      run (run (run c es) (gather g hub)) (spread hub s) := by
    simp [run, List.foldl_append]
  rw [hsplit]
  constructor
  · intro h
    rcases never_invented _ _ k a h with ⟨i, hi⟩ | ⟨i, hi⟩
    · rcases never_invented _ _ i a hi with ⟨i', hi'⟩ | ⟨i', hi'⟩
      · exact ⟨i', hi'⟩
      · simp [gather] at hi'
    · simp [spread] at hi
  · rintro ⟨i, hi⟩
    exact spread_delivers _ hub s k hk a
      (gather_delivers _ g hub i (hcover i a hi) a hi)

/-- So any two nodes hold the same records. -/
theorem same_records (c : Nodes α) (es : List (Event α)) (g s : List Nat) (hub : Nat)
    (hcover : ∀ i a, a ∈ run c es i → i ∈ g) :
    ∀ k ∈ s, ∀ l ∈ s, ∀ a,
      a ∈ run c (es ++ gather g hub ++ spread hub s) k ↔
      a ∈ run c (es ++ gather g hub ++ spread hub s) l := by
  intro k hk l hl a
  rw [converge c es g s hub hcover k hk, converge c es g s hub hcover l hl]

/-! ### Which readings a node may act on at once -/

/-- A reading's answer depends only on which records are held. -/
def OrderBlind (f : List α → Bool) : Prop :=
  ∀ S T, (∀ a, a ∈ S ↔ a ∈ T) → f S = f T

/-- Once yes, yes after any more records. -/
def Monotone (f : List α → Bool) : Prop :=
  ∀ S T, Sub S T → f S = true → f T = true

/-- Safe to act on at once: a yes at any node is never taken back, by
any schedule of writes and messages. -/
def SafeAnywhere (f : List α → Bool) : Prop :=
  ∀ (c : Nodes α) (es : List (Event α)) k, f (c k) = true → f (run c es k) = true

/-- CALM, both halves, in this setting: a reading is safe to act on at
once, at any node, exactly when it is monotone. -/
theorem safe_iff_monotone (f : List α → Bool) (hblind : OrderBlind f) :
    SafeAnywhere f ↔ Monotone f := by
  constructor
  · intro hsafe S T hST hS
    -- Node 0 holds S, node 1 holds T; node 1 sends to node 0.
    let c : Nodes α := fun k => if k = 0 then S else T
    have h := hsafe c [.send 1 0] 0 (by simp [c, hS])
    have hsame : ∀ a, a ∈ run c [.send 1 0] 0 ↔ a ∈ T := by
      intro a
      simp only [run, List.foldl, apply, upd, c]
      simp only [ite_true, List.mem_append]
      constructor
      · rintro (h | h)
        · exact hST a h
        · simpa using h
      · intro h; exact .inr (by simpa using h)
    rw [hblind _ _ hsame] at h
    exact h
  · intro hmono c es k h
    exact hmono _ _ (never_lost c es k) h

/-- Holding a given record is monotone: a decision, once written as a
record, can be acted on anywhere. -/
theorem holding_is_monotone [DecidableEq α] (a : α) : Monotone (fun S => S.contains a) := by
  intro S T hST h
  simp only [List.contains_iff_mem] at h ⊢
  exact hST a h

/-! ### An absence, read at two nodes -/

/-- "A grant is held and no removal names it." -/
def grantHeld (S : List String) : Bool := S.contains "grant" && !S.contains "removal"

/-- Two nodes, same moment: one has seen the removal, one has not. They
answer differently, and the second answer is taken back once the
removal arrives. So a reading of an absence can't be acted on without
waiting; one intake must decide it, and write the decision as a record. -/
theorem absence_is_not_safe :
    let c : Nodes String := fun k => if k = 0 then ["grant", "removal"] else ["grant"]
    grantHeld (c 0) = false ∧ grantHeld (c 1) = true ∧
    grantHeld (run c [.send 0 1] 1) = false := by
  decide

end Cluster
