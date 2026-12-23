-- SPDX-License-Identifier: MPL-2.0

/- One reader and one snapshot of enumerable records. The host supplies
   disclosure decisions. Natural numbers represent identifiers in the
   host's ordering. Only the row count limits a page here. -/
namespace Query

structure Candidate where
  collection : Nat
  id : Nat
  readable : Bool

def visible (collection : Nat) (r : Candidate) : Bool :=
  r.collection == collection && r.readable

def get (rows : List Candidate) (collection key : Nat) : Option Candidate :=
  (rows.filter (visible collection)).find? (·.id == key)

def ids (rows : List Candidate) (collection : Nat) : List Nat :=
  (rows.filter (visible collection)).map Candidate.id

theorem exactGet {rows : List Candidate} {collection key : Nat} {r : Candidate}
    (hit : get rows collection key = some r) :
    r ∈ rows ∧ r.collection = collection ∧ r.readable = true ∧ r.id = key := by
  unfold get at hit
  have member := List.mem_of_find?_eq_some hit
  have matchesKey := List.find?_some hit
  simp only [List.mem_filter, visible, Bool.and_eq_true, beq_iff_eq] at member
  exact ⟨member.1, member.2.1, member.2.2, eq_of_beq matchesKey⟩

theorem available (rows : List Candidate) (collection key : Nat) :
    (get rows collection key).isSome = true ↔ key ∈ ids rows collection := by
  simp [get, ids, List.find?_isSome, List.mem_map, and_assoc]

def after : Option Nat → Nat → Bool
  | none, _ => true
  | some cursor, key => decide (cursor < key)

structure Page where
  items : List Nat
  next : Option Nat

-- Only a truncated page carries a continuation. Zero requests all rows.
def page (xs : List Nat) (limit : Nat) : Page :=
  if 0 < limit ∧ limit < xs.length then
    let items := xs.take limit
    ⟨items, items.getLast?⟩
  else ⟨xs, none⟩

def list (rows : List Candidate) (collection : Nat) (cursor : Option Nat) (limit : Nat) : Page :=
  page ((ids rows collection).filter (after cursor)) limit

theorem count (xs : List Nat) (limit : Nat) :
    (page xs limit).items.length = if limit = 0 then xs.length else min limit xs.length := by
  unfold page
  split <;> simp only [List.length_take] <;> split <;> omega

theorem more (xs : List Nat) (limit : Nat) :
    (page xs limit).next.isSome = true ↔ 0 < limit ∧ limit < xs.length := by
  unfold page
  split
  · next h =>
    have nonempty : xs.take limit ≠ [] := by
      intro empty
      have len := congrArg List.length empty
      simp only [List.length_take, List.length_nil] at len
      omega
    exact iff_of_true (List.getLast?_isSome.mpr nonempty) h
  · next h => simp [h]

theorem last {xs : List Nat} {limit key : Nat} (next : (page xs limit).next = some key) :
    (page xs limit).items.getLast? = some key := by
  unfold page at *
  split at next <;> simp_all

-- Every delivered key can also be read directly.
theorem scope {rows : List Candidate} {collection limit key : Nat} {cursor : Option Nat}
    (member : key ∈ (list rows collection cursor limit).items) :
    (get rows collection key).isSome = true ∧ after cursor key = true := by
  rw [available, ← List.mem_filter]
  unfold list page at member
  split at member
  · exact List.mem_of_mem_take member
  · exact member

theorem ordered (rows : List Candidate) (collection limit : Nat) (cursor : Option Nat)
    (sorted : (ids rows collection).Pairwise (· < ·)) :
    (list rows collection cursor limit).items.Pairwise (· < ·) := by
  have remaining := sorted.filter (after cursor)
  unfold list page
  split
  · exact remaining.take
  · exact remaining

theorem progress {rows : List Candidate} {collection limit cursor key : Nat}
    (next : (list rows collection (some cursor) limit).next = some key) :
    cursor < key := by
  have hit := scope (rows := rows) (collection := collection) (limit := limit)
    (cursor := some cursor) (List.mem_of_getLast? (last next))
  exact of_decide_eq_true hit.2

-- Inserting any number of hidden or unrelated rows anywhere preserves
-- both answers, including whether another page exists.
theorem hidden (left extra right : List Candidate) (collection key limit : Nat)
    (cursor : Option Nat)
    (no : ∀ r ∈ extra, r.collection ≠ collection ∨ r.readable = false) :
    get (left ++ extra ++ right) collection key = get (left ++ right) collection key ∧
    list (left ++ extra ++ right) collection cursor limit =
      list (left ++ right) collection cursor limit := by
  have empty : extra.filter (visible collection) = [] := by
    apply List.filter_eq_nil_iff.mpr
    intro r member
    rcases no r member with h | h <;> simp [visible, h]
  simp [get, list, ids, List.filter_append, empty]

-- In a strictly ordered view the last delivered key separates the
-- delivered prefix from exactly the unread suffix.
private theorem suffix (front rest : List Nat) (key : Nat)
    (sorted : (front ++ [key] ++ rest).Pairwise (· < ·)) :
    (front ++ [key] ++ rest).filter (after (some key)) = rest := by
  obtain ⟨first, _, cross⟩ := List.pairwise_append.mp sorted
  have earlier : front.filter (after (some key)) = [] := by
    apply List.filter_eq_nil_iff.mpr
    intro x member
    have lt := (List.pairwise_append.mp first).2.2 x member key (by simp)
    simpa [after] using Nat.lt_asymm lt
  have later : rest.filter (after (some key)) = rest := by
    apply List.filter_eq_self.mpr
    intro x member
    exact decide_eq_true (cross key (by simp) x member)
  rw [List.filter_append, List.filter_append, earlier, later]
  simp [after]

theorem resume (xs : List Nat) (cursor : Option Nat) (limit key : Nat)
    (sorted : xs.Pairwise (· < ·))
    (next : (page (xs.filter (after cursor)) limit).next = some key) :
    (page (xs.filter (after cursor)) limit).items ++ xs.filter (after (some key)) =
      xs.filter (after cursor) ∧
    (xs.filter (after (some key))).length < (xs.filter (after cursor)).length := by
  have cut := (more _ _).mp (show (page (xs.filter (after cursor)) limit).next.isSome = true
    by rw [next]; rfl)
  simp only [page, ite_eq_left cut] at next ⊢
  have ahead := (List.mem_filter.mp (List.mem_of_mem_take (List.mem_of_getLast? next))).2
  have narrow : (xs.filter (after cursor)).filter (after (some key)) =
      xs.filter (after (some key)) := by
    rw [List.filter_filter]
    apply List.filter_congr
    intro x _
    cases cursor with
    | none => simp [after]
    | some old =>
      by_cases h : key < x
      · simp [after, h, Nat.lt_trans (of_decide_eq_true ahead : old < key) h]
      · simp [after, h]
  let ys := xs.filter (after cursor)
  obtain ⟨front, delivered⟩ := List.getLast?_eq_some_iff.mp next
  have parts : front ++ [key] ++ ys.drop limit = ys := by
    rw [← delivered, List.take_append_drop]
  have tail := suffix front (ys.drop limit) key (by rw [parts]; exact sorted.filter _)
  rw [parts] at tail
  rw [← narrow, tail, List.take_append_drop, List.length_drop]
  exact ⟨rfl, Nat.sub_lt (Nat.lt_trans cut.1 cut.2) cut.1⟩

-- Each request starts again from the same view with just the new cursor.
def collect (rows : List Candidate) (collection limit : Nat) : Nat → Option Nat → List Nat
  | 0, _ => []
  | fuel + 1, cursor =>
    let result := list rows collection cursor limit
    result.items ++ match result.next with
      | none => []
      | some key => collect rows collection limit fuel (some key)

theorem complete (rows : List Candidate) (collection limit fuel : Nat) (cursor : Option Nat)
    (sorted : (ids rows collection).Pairwise (· < ·))
    (enough : ((ids rows collection).filter (after cursor)).length ≤ fuel) :
    collect rows collection limit fuel cursor = (ids rows collection).filter (after cursor) := by
  induction fuel generalizing cursor with
  | zero => exact (List.eq_nil_of_length_eq_zero (Nat.eq_zero_of_le_zero enough)).symm
  | succ fuel ih =>
    simp only [collect, list]
    cases next : (page ((ids rows collection).filter (after cursor)) limit).next with
    | none =>
      have stop := (not_congr (more ((ids rows collection).filter (after cursor)) limit)).mp
        (by simp [next])
      simp [page, stop]
    | some key =>
      obtain ⟨joined, smaller⟩ := resume _ cursor limit key sorted next
      exact (congrArg (_ ++ ·) (ih (some key) (by omega))).trans joined

end Query
