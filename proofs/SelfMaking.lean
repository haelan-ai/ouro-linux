-- SPDX-License-Identifier: MPL-2.0

import Ring

/-! The check itself, read from the node: closing 6 to 1. -/

/-! ## Piece 12: closing 6 to 1 for the check itself

Until now the check was fixed Lean code: the node was made of what it
makes, except the thing that does the making. Here the check in force is
read from the node's records. An `upgrade` record names the next check,
and the theorems hold for ANY set of checks (`library`), so they hold
for checks nobody has written yet.

What had to stay fixed is the `core`: the few lines no upgrade can
change, or an upgrade could undo the ring itself. -/

namespace SelfMaking

open Whole (rulesField trusted byPerson candidate refusal)

/-- A check: given the node, admit this record or not. -/
abbrev Check := Node → Record → Bool

/-- The check named at the start, in the rules record. -/
def initial (node : Node) : String := (rulesField node "check").head?.getD ""

/-- The check in force: named by the latest upgrade record, or the
initial one if there has been no upgrade. -/
def inForce (node : Node) : String :=
  match node.reverse.find? (·.kind == "upgrade") with
  | some u => (u.fields.lookup "check").getD ""
  | none   => initial node

/-- Its source is a signature, or a record the node has. -/
def sourceOk (node : Node) (r : Record) : Bool :=
  match r.source with
  | .signed _  => true
  | .record id => (node.find id).isSome

/-- The core: what no upgrade can change.
* the intake's own kinds are never admitted (rule 3: one way in);
* every source is a signature or a record the node has (rule 6);
* an upgrade is signed by a trusted person (6 to 1). -/
def core (node : Node) (r : Record) : Bool :=
  !(r.kind == "rules" || r.kind == "refusal") && sourceOk node r &&
  (r.kind != "upgrade" || byPerson node r)

def intake (library : String → Check) (node : Node) (p : Proposal) : Node :=
  if core node (candidate node p) && library (inForce node) node (candidate node p) then
    node ++ [candidate node p]
  else
    node ++ [refusal node p]

def rules (root : String) (keys : List String) (measurer check : String) : Record :=
  { Whole.rules root keys measurer with
    fields := ("check", check) :: (Whole.rules root keys measurer).fields }

inductive Reachable (library : String → Check) : Node → Prop where
  | start (root : String) (keys : List String) (measurer check : String) :
      Reachable library [rules root keys measurer check]
  | step {node : Node} (p : Proposal) :
      Reachable library node → Reachable library (intake library node p)

variable {library : String → Check}

theorem one_new_record (node : Node) (p : Proposal) :
    ∃ r, intake library node p = node ++ [r] ∧
      ((r = candidate node p ∧ core node r = true ∧ library (inForce node) node r = true) ∨
        r = refusal node p) := by
  unfold intake
  split
  · rename_i h
    simp only [Bool.and_eq_true] at h
    exact ⟨_, rfl, .inl ⟨rfl, h.1, h.2⟩⟩
  · exact ⟨_, rfl, .inr rfl⟩

theorem starts_with_rules {node : Node} (h : Reachable library node) :
    ∃ root keys measurer check rest, node = rules root keys measurer check :: rest := by
  induction h with
  | start root keys measurer check => exact ⟨root, keys, measurer, check, [], rfl⟩
  | @step node p _ ih =>
    obtain ⟨root, keys, measurer, check, rest, rfl⟩ := ih
    obtain ⟨r, he, _⟩ := one_new_record (library := library) (rules root keys measurer check :: rest) p
    exact ⟨root, keys, measurer, check, rest ++ [r], by rw [he]; rfl⟩

/-- Rule 6 holds whatever the checks in the library are. -/
theorem every_record_leads_back {node : Node} :
    Reachable library node → ∀ r ∈ node, LeadsToSignature node r := by
  intro h
  induction h with
  | start root keys measurer check =>
    intro r hr
    simp only [List.mem_singleton] at hr
    subst hr
    exact .signed (key := root) rfl
  | @step node p hreach ih =>
    obtain ⟨root, keys, measurer, check, rest, hnode⟩ := starts_with_rules hreach
    obtain ⟨new, he, hnew⟩ := one_new_record (library := library) node p
    rw [he]
    intro r hr
    simp only [List.mem_append, List.mem_singleton] at hr
    rcases hr with hr | rfl
    · exact (ih r hr).extend _
    · rcases hnew with ⟨-, hc, -⟩ | rfl
      · simp only [core, Bool.and_eq_true] at hc
        have hsrc := hc.1.2
        cases hs : r.source with
        | signed k => exact .signed hs
        | record id =>
          simp only [sourceOk, hs] at hsrc
          obtain ⟨parent, hp⟩ := Option.isSome_iff_exists.mp hsrc
          have hmem : parent ∈ node := List.mem_of_find?_eq_some hp
          refine .caused hs ?_ ((ih parent hmem).extend _)
          simp [Node.find, List.find?_append] at hp ⊢
          simp [hp]
      · subst hnode
        refine .caused (id := 1) (parent := rules root keys measurer check) rfl ?_
          (.signed (key := root) rfl)
        simp [Node.find, rules, Whole.rules]

/-- Every record after the first passed the core and the check that was
in force when it came in, or is the intake's own refusal. -/
def Admitted (library : String → Check) (before : Node) (r : Record) : Prop :=
  (core before r = true ∧ library (inForce before) before r = true) ∨
  (r.kind = "refusal" ∧ r.writer = "intake" ∧ r.source = .record 1)

theorem every_record_admitted {node : Node} (h : Reachable library node) :
    ∀ (i : Nat) (hi : i < node.length), 0 < i → Admitted library (node.take i) node[i] := by
  induction h with
  | start root keys measurer check =>
    intro i hi hpos
    simp at hi; omega
  | @step node p hreach ih =>
    obtain ⟨new, he, hnew⟩ := one_new_record (library := library) node p
    rw [he]
    intro i hi hpos
    simp only [List.length_append, List.length_singleton] at hi
    by_cases hlt : i < node.length
    · rw [List.take_append_of_le_length (Nat.le_of_lt hlt), List.getElem_append_left hlt]
      exact ih i hlt hpos
    · have heq : i = node.length := by omega
      subst heq
      rw [List.take_left' rfl]
      simp only [List.getElem_append_right (Nat.le_refl _), Nat.sub_self,
        List.getElem_singleton]
      rcases hnew with ⟨rfl, hc, hl⟩ | rfl
      · exact .inl ⟨hc, hl⟩
      · exact .inr ⟨rfl, rfl, rfl⟩

/-- Adding a record that is not an upgrade leaves the check in force as
it was (on a node that starts with its rules). -/
theorem inForce_append_other {node : Node} {x : Record}
    (hstart : ∃ r rest, node = r :: rest ∧ r.id = 1)
    (hx : (x.kind == "upgrade") = false) :
    inForce (node ++ [x]) = inForce node := by
  obtain ⟨r, rest, rfl, hid⟩ := hstart
  have h1 : ((r :: rest) ++ [x]).reverse.find? (·.kind == "upgrade") =
      (r :: rest).reverse.find? (·.kind == "upgrade") := by
    rw [List.reverse_append, List.reverse_singleton, List.singleton_append,
      List.find?_cons, hx]
  have h2 : initial ((r :: rest) ++ [x]) = initial (r :: rest) := by
    simp [initial, rulesField, Node.find, hid]
  unfold inForce
  rw [h1, h2]

/-- 6 to 1 for the check itself: whenever the check in force changes,
the record that changed it is an upgrade, signed by a key the node
trusted, and admitted by the check that was in force before it. -/
theorem check_changes_only_by_signed_upgrade {node : Node} (h : Reachable library node)
    (i : Nat) (hi : i < node.length) (hpos : 0 < i)
    (hchange : inForce (node.take (i + 1)) ≠ inForce (node.take i)) :
    node[i].kind = "upgrade" ∧
    (∃ k, node[i].source = .signed k ∧ trusted (node.take i) k = true) ∧
    library (inForce (node.take i)) (node.take i) node[i] = true := by
  obtain ⟨root, keys, measurer, check, rest, hnode⟩ := starts_with_rules h
  have hup : (node[i].kind == "upgrade") = true := by
    cases hk : (node[i].kind == "upgrade") with
    | true => rfl
    | false =>
      exfalso; apply hchange
      rw [← List.take_append_getElem hi]
      apply inForce_append_other _ hk
      subst hnode
      cases i with
      | zero => omega
      | succ j => exact ⟨rules root keys measurer check, rest.take j, by simp, rfl⟩
  have hk : node[i].kind = "upgrade" := by simpa using hup
  refine ⟨hk, ?_⟩
  rcases every_record_admitted h i hi hpos with ⟨hc, hl⟩ | ⟨hr, -, -⟩
  · refine ⟨?_, hl⟩
    simp only [core, Bool.and_eq_true, Bool.or_eq_true, bne_iff_ne, ne_eq, hk,
      not_true_eq_false, false_or] at hc
    have hp := hc.2
    cases hs : node[i].source with
    | signed k =>
      simp only [byPerson, hs, Bool.and_eq_true] at hp
      exact ⟨k, rfl, hp.1⟩
    | record id => simp [byPerson, hs] at hp
  · rw [hk] at hr; exact absurd hr (by decide)

/-! ### A run: two checks, one upgrade -/

/-- v1 is the whole ring's check from piece 11, which also lets upgrades
in (the core has already checked their signature). v2 is the same, but
it also refuses anything written by "storage". -/
def checks : String → Check
  | "v1" => fun node r => r.kind == "upgrade" || Whole.check node r
  | "v2" => fun node r => (r.kind == "upgrade" || Whole.check node r) && r.writer != "storage"
  | _    => fun _ _ => false

def asks : List Proposal :=
  [ { kind := "upgrade", fields := [("check", "v3")],
      source := .record 1, writer := "network" },
    { kind := "upgrade", fields := [("check", "v2")],
      source := .signed "haelan", writer := "haelan" } ]

def final : Node := asks.foldl (intake checks) [rules "ceremony" ["haelan"] "tpm" "v1"]

#eval final.map (fun r => (r.id, r.writer, r.kind, r.fields))
#eval inForce final

end SelfMaking

