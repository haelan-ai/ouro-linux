-- SPDX-License-Identifier: MPL-2.0

import Ring
import SelfMaking

/-! Which parts of the ring are monotone: the ring read through CALM. -/

/-! ## Piece 18: which parts of the ring are monotone

CALM (Consistency As Logical Monotonicity, Hellerstein and Alvaro): a
program can run without coordination, in any order, exactly when it is
monotone. `Building.lean` proved the half we use: monotone parts end at
the same facts in any order.

Here a reading of the node (a question the node answers from its
records) is monotone if, once it answers yes, it still answers yes after
any records are added. The node only ever grows at the end, so "added"
means appended.

Proven below:
- Monotone: the history itself, leading back to a signature (rule 6),
  the start (trusted keys, measurer), a record's source, and the removal
  records themselves.
- Not monotone: what the node holds, what a part was granted, the
  intake's own check, and the check in force. Each reads an absence: no
  removal names it, no later upgrade replaced it.
- The bridge: the intake reads those absences once, in order, and writes
  its answer as a record. From then on the answer is a fact in the
  history, and the history is monotone. -/

namespace Calm

open Whole (trusted isMeasurer byPart byPerson granted check intake rules Reachable)
open Holds (holds isRemoved)

/-- A yes from this reading stays a yes as the node grows. -/
def StaysTrue (f : Node → Bool) : Prop :=
  ∀ node more, f node = true → f (node ++ more) = true

/-! ### Monotone -/

/-- Finding a record by id: once found, always found, and the same one. -/
theorem find_stays {node : Node} {id : Nat} {r : Record} (more : List Record) :
    node.find id = some r → (node ++ more).find id = some r := by
  intro h
  simp [Node.find, List.find?_append] at h ⊢
  simp [h]

/-- Rule 6 is monotone: a record that leads back to a signature always will. -/
theorem leads_back_stays {node : Node} {r : Record} (more : List Record) :
    LeadsToSignature node r → LeadsToSignature (node ++ more) r :=
  LeadsToSignature.extend more

/-- The rules record's fields, once there, never change. -/
theorem rulesField_stays {node : Node} (more : List Record) (name : String)
    (h : (node.find 1).isSome) :
    Whole.rulesField (node ++ more) name = Whole.rulesField node name := by
  obtain ⟨r, hr⟩ := Option.isSome_iff_exists.mp h
  simp [Whole.rulesField, find_stays more hr, hr]

/-- A trusted key stays trusted. -/
theorem trusted_stays (key : String) : StaysTrue (fun n => trusted n key) := by
  intro node more h
  cases hf : node.find 1 with
  | none => simp [trusted, Whole.rulesField, hf] at h
  | some r =>
    simp only [trusted] at h ⊢
    rw [rulesField_stays more "key" (by simp [hf])]
    exact h

/-- The measurer stays the measurer. -/
theorem isMeasurer_stays (key : String) : StaysTrue (fun n => isMeasurer n key) := by
  intro node more h
  cases hf : node.find 1 with
  | none => simp [isMeasurer, Whole.rulesField, hf] at h
  | some r =>
    simp only [isMeasurer] at h ⊢
    rw [rulesField_stays more "measurer" (by simp [hf])]
    exact h

/-- A record written by a part on a record the node has stays so. -/
theorem byPart_stays (r : Record) : StaysTrue (fun n => byPart n r) := by
  intro node more h
  unfold byPart at h ⊢
  cases hs : r.source with
  | signed k => simp [hs] at h
  | record id =>
    simp only [hs, Option.isSome_iff_exists] at h ⊢
    obtain ⟨p, hp⟩ := h
    exact ⟨p, find_stays more hp⟩

/-- A record signed by a trusted person stays so. -/
theorem byPerson_stays (r : Record) : StaysTrue (fun n => byPerson n r) := by
  intro node more h
  unfold byPerson at h ⊢
  cases hs : r.source with
  | record id => simp [hs] at h
  | signed k =>
    simp only [hs, Bool.and_eq_true] at h ⊢
    exact ⟨trusted_stays k node more h.1, h.2⟩

/-- A removal, once recorded, is recorded forever. -/
theorem isRemoved_stays (r : Record) : StaysTrue (fun n => isRemoved n r) := by
  intro node more h
  simp only [isRemoved, List.any_append, Bool.or_eq_true] at h ⊢
  exact .inl h

/-- The history only grows: every run of the intake keeps what was there. -/
theorem history_grows (node : Node) (ps : List Proposal) :
    ∃ more, ps.foldl intake node = node ++ more := by
  induction ps generalizing node with
  | nil => exact ⟨[], by simp⟩
  | cons p ps ih =>
    obtain ⟨r, hr, _⟩ := Whole.one_new_record node p
    obtain ⟨more, hm⟩ := ih (intake node p)
    refine ⟨r :: more, ?_⟩
    rw [List.foldl_cons, hm, hr]
    simp

/-- So a monotone reading, once true, is true in every future of the
node, whatever is proposed next and in whatever order. Any part may act
on it at once, without waiting for or asking anyone. -/
theorem stays_true_from_here {f : Node → Bool} (hf : StaysTrue f) {node : Node}
    (h : f node = true) (ps : List Proposal) : f (ps.foldl intake node) = true := by
  obtain ⟨more, hm⟩ := history_grows node ps
  rw [hm]
  exact hf node more h

/-- The bridge: whatever the intake decides is a record from then on, in
every future of the node. -/
theorem decision_stays (node : Node) (p : Proposal) (ps : List Proposal) :
    ∃ r, intake node p = node ++ [r] ∧ r ∈ ps.foldl intake (intake node p) := by
  obtain ⟨r, hr, _⟩ := Whole.one_new_record node p
  obtain ⟨more, hm⟩ := history_grows (intake node p) ps
  refine ⟨r, hr, ?_⟩
  rw [hm, hr]
  simp

/-! ### Not monotone: each reads an absence -/

def start : Node := [rules "ceremony" ["haelan"] "tpm"]

/-- The person `haelan` grants network the kind network.Link. -/
def giveGrant : Proposal :=
  { kind := "grant", fields := [("part", "network"), ("kind", "network.Link")],
    source := .signed "haelan", writer := "haelan" }

/-- `haelan` removes that grant (record 2). -/
def removeGrant : Proposal :=
  { kind := "removal", fields := [("removes", "2")],
    source := .signed "haelan", writer := "haelan" }

def granted1 : Node := intake start giveGrant
def removed2 : Node := intake granted1 removeGrant

/-- Both nodes are ones the intake can build, and the second only adds. -/
theorem both_reachable :
    Reachable granted1 ∧ Reachable removed2 ∧ ∃ more, removed2 = granted1 ++ more :=
  ⟨.step _ (.start _ _ _), .step _ (.step _ (.start _ _ _)),
   ⟨_, (Whole.one_new_record granted1 removeGrant).choose_spec.1⟩⟩

/-- What the node holds is not monotone: the grant is held, then is not. -/
theorem holds_not_monotone :
    (∃ g ∈ holds granted1, g.kind = "grant") ∧
    ¬ (∃ g ∈ holds removed2, g.kind = "grant") := by
  decide +kernel

/-- Rule 2's reading is not monotone: granted, then not. -/
theorem granted_not_monotone :
    granted granted1 "network" "network.Link" = true ∧
    granted removed2 "network" "network.Link" = false := by
  decide +kernel

/-- The intake's check is not monotone: the same removal is admitted on
the first node and refused on the second, because what it removes is no
longer held. -/
theorem check_not_monotone :
    let r : Record := { id := 3, kind := "removal", fields := [("removes", "2")],
                        source := .signed "haelan", writer := "haelan" }
    check granted1 r = true ∧ check removed2 r = false := by
  decide +kernel

/-- The check in force (piece 12) is not monotone: an upgrade replaces it. -/
theorem inForce_not_monotone :
    let n : Node := [SelfMaking.rules "ceremony" ["haelan"] "tpm" "v1"]
    let up : Record := { id := 2, kind := "upgrade", fields := [("check", "v2")],
                         source := .signed "haelan", writer := "haelan" }
    SelfMaking.inForce n = "v1" ∧ SelfMaking.inForce (n ++ [up]) = "v2" := by
  decide +kernel

end Calm
