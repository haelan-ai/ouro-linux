-- SPDX-License-Identifier: MPL-2.0

import Definitions

/- A refinement names one parent. Follow it only while the reader can
   see each entry. Every existing chain has an intrinsic bound, the
   serial of its first entry plus one. New libraries can increase the
   size of the catalog but cannot extend an existing chain. -/
namespace Fields
open Definitions

def lineage (g : Grants) (who : String) (c : Catalog) (k : Key) : Nat → List Key
  | 0 => []
  | n + 1 =>
    if g.read who k then
      match lookup c k with
      | none => []
      | some e => k :: (match e.written.uses with
        | [parent] => lineage g who c parent n
        | _ => [])
    else []

theorem everyStepAuthorized (g : Grants) (who : String) (c : Catalog)
    (k x : Key) (n : Nat) (seen : x ∈ lineage g who c k n) : g.read who x = true := by
  induction n generalizing k with
  | zero => simp [lineage] at seen
  | succ n ih =>
    simp only [lineage] at seen
    split at seen
    · rename_i allowed
      split at seen
      · contradiction
      · rcases List.mem_cons.mp seen with same | tail
        · exact same.symm ▸ allowed
        · split at tail
          · exact ih _ tail
          · contradiction
    · contradiction

theorem stableLineage (writers readers : Grants) (ps : List Proposal) (who : String)
    {c : Catalog} (valid : Ordered c) {k : Key} {e : Entry} (old : lookup c k = some e)
    (m n : Nat) (left : e.serial < m) (right : e.serial < n) :
    lineage readers who (run writers c ps) k m = lineage readers who c k n := by
  induction m generalizing k e n with
  | zero => omega
  | succ m ih =>
    cases n with
    | zero => omega
    | succ n =>
      simp only [lineage, preserved writers ps c old, old]
      split
      · congr 1
        split
        · rename_i parent single
          have used : parent ∈ e.written.uses := by simp [single]
          obtain ⟨prior, earlier, smaller⟩ := (valid k e old).2 parent used
          exact ih earlier n (by omega) (by omega)
        · rfl
      · rfl

theorem sameExplanation (writers readers : Grants) (ps : List Proposal) (who : String)
    {c : Catalog} (valid : Ordered c) {k : Key} {e : Entry} (old : lookup c k = some e) :
    lineage readers who (run writers c ps) k (run writers c ps).length =
    lineage readers who c k c.length :=
  stableLineage writers readers ps who valid old _ _
    (ordered writers ps valid k e (preserved writers ps c old)).1 (valid k e old).1

/- A reader can lose a middle step. The visible result is always a
   prefix of the earlier one, even if a later parent is still readable. -/
theorem restrictedPrefix (less more : Grants) (who : String) (c : Catalog)
    (n : Nat) (k : Key)
    (restricted : ∀ x, less.read who x = true → more.read who x = true) :
    ∃ suffix, lineage less who c k n ++ suffix = lineage more who c k n := by
  induction n generalizing k with
  | zero => exact ⟨[], rfl⟩
  | succ n ih =>
    by_cases allowed : less.read who k = true
    · simp only [lineage, allowed, restricted k allowed, ite_true]
      split
      · exact ⟨[], rfl⟩
      · split
        · rename_i parent _
          obtain ⟨suffix, eq⟩ := ih parent
          exact ⟨suffix, by simp only [List.cons_append, eq]⟩
        · exact ⟨[], rfl⟩
    · have empty : lineage less who c k (n + 1) = [] := by simp [lineage, allowed]
      exact ⟨_, by rw [empty, List.nil_append]⟩

theorem restrictedAfterExtension (writers less more : Grants) (who : String)
    (ps : List Proposal) {c : Catalog} (valid : Ordered c)
    {k : Key} {e : Entry} (old : lookup c k = some e)
    (restricted : ∀ x, less.read who x = true → more.read who x = true) :
    ∃ suffix, lineage less who (run writers c ps) k (run writers c ps).length ++ suffix =
      lineage more who c k c.length := by
  rw [sameExplanation writers less ps who valid old]
  exact restrictedPrefix less more who c c.length k restricted

/- Hidden entries may differ arbitrarily. With the same traversal bound
   and no difference in readable entries, the path is indistinguishable. -/
theorem hiddenChanges (g : Grants) (who : String) (a b : Catalog)
    (agree : ∀ x, g.read who x = true → lookup a x = lookup b x)
    (n : Nat) (k : Key) :
    lineage g who a k n = lineage g who b k n := by
  induction n generalizing k with
  | zero => rfl
  | succ n ih =>
    simp only [lineage]
    split
    · rename_i allowed
      rw [agree k allowed]
      split
      · rfl
      · congr 1
        split
        · exact ih _
        · rfl
    · rfl

/- The compiled comparison is independent of the resolved nature.
   Change a comparison and the evidence available for a graph stays put.
   Reclassify the measurement with the same explicit comparison and
   a baseline comparison still makes the same decision. -/
inductive Compare where
  | change | sample
  deriving DecidableEq

def policy (reading : Bool) (explicit : Option Compare) : Compare :=
  explicit.getD (if reading then .sample else .change)

def graph (reading masked : Bool) (_ : Compare) : Bool := reading && !masked

theorem comparisonIndependent (a b : Bool) (rule : Compare) :
    policy a (some rule) = policy b (some rule) := rfl

theorem sameSeries (reading masked : Bool) (a b : Compare) :
    graph reading masked a = graph reading masked b := rfl

end Fields
