-- SPDX-License-Identifier: MPL-2.0

/-! The ring in Lean, piece by piece. -/

/-! ## Piece 1: a record and its source -/

/-- Where a record came from. -/
inductive Source where
  /-- A person signed it. `key` names the person's signing key. -/
  | signed (key : String)
  /-- Another record caused it. `id` names that record. -/
  | record (id : Nat)
  deriving Repr, DecidableEq

/-- A record: named fields, kept with their source. -/
structure Record where
  id     : Nat
  kind   : String
  fields : List (String × String)
  source : Source
  /-- Who wrote it: a person's key, or a part's name. (Piece 9.) -/
  writer : String := ""
  deriving Repr, DecidableEq

/-! ## Piece 2: the node's records, and leading back to a signature -/

/-- The node, for now, is just its records. -/
abbrev Node := List Record

/-- Find the record with this id on the node, if there is one. -/
def Node.find (node : Node) (id : Nat) : Option Record :=
  List.find? (fun r => r.id == id) node

/-- A record leads back to a signature on this node. There are two ways
to show it, and a proof must use them a finite number of times. -/
inductive LeadsToSignature (node : Node) : Record → Prop where
  /-- A signed record leads back to a signature: itself. -/
  | signed {r : Record} {key : String} :
      r.source = .signed key →
      LeadsToSignature node r
  /-- A record caused by another record leads back to a signature if
  that other record is on the node and leads back to one. -/
  | caused {r parent : Record} {id : Nat} :
      r.source = .record id →
      node.find id = some parent →
      LeadsToSignature node parent →
      LeadsToSignature node r

/-! ### Examples -/

def linkConfig : Record :=
  { id := 1, kind := "network.Link",
    fields := [("name", "eth0"), ("mtu", "1500")],
    source := .signed "haelan" }

def linkState : Record :=
  { id := 2, kind := "network.Link.state",
    fields := [("name", "eth0"), ("up", "true")],
    source := .record 1 }

/-- A record whose source points at a record the node does not have. -/
def orphan : Record :=
  { id := 3, kind := "network.Link.state",
    fields := [("name", "eth1")],
    source := .record 99 }

def node1 : Node := [linkConfig, linkState, orphan]

/-- The link's state leads back to the person's signature. -/
theorem linkState_leads_back : LeadsToSignature node1 linkState :=
  .caused rfl rfl (.signed rfl)

/-- The orphan does not: record 99 is not on the node. -/
theorem orphan_does_not : ¬ LeadsToSignature node1 orphan := by
  intro h
  cases h with
  | signed hs => cases hs
  | caused hs hf _ =>
    cases hs
    simp [Node.find, node1, linkConfig, linkState, orphan] at hf

/-! ## Piece 3: the one way in -/

/-- What someone asks the node to keep: a record without an id yet. -/
structure Proposal where
  kind   : String
  fields : List (String × String)
  source : Source
  writer : String := ""

/-- The intake's check on a proposal's source. A signature must come
from a trusted key; a record source must already be on the node. -/
def admits (trusted : List String) (node : Node) : Source → Bool
  | .signed key => trusted.contains key
  | .record id  => (node.find id).isSome

/-- The intake: keep the proposal as a new record if it is admitted,
otherwise leave the node as it was. -/
def intake (trusted : List String) (node : Node) (p : Proposal) : Node :=
  if admits trusted node p.source then
    node ++ [{ id := node.length + 1, kind := p.kind,
               fields := p.fields, source := p.source }]
  else
    node

/-- The nodes that can exist: start empty, and change only through
the intake. There is no other way to build one. -/
inductive Reachable (trusted : List String) : Node → Prop where
  | empty : Reachable trusted []
  | step {node : Node} (p : Proposal) :
      Reachable trusted node →
      Reachable trusted (intake trusted node p)

/-! ### Example run -/

def run1 : Node :=
  let n0 : Node := []
  let n1 := intake ["haelan"] n0
    { kind := "network.Link", fields := [("name", "eth0")], source := .signed "haelan" }
  let n2 := intake ["haelan"] n1
    { kind := "network.Link.state", fields := [("up", "true")], source := .record 1 }
  let n3 := intake ["haelan"] n2
    { kind := "network.Link", fields := [("name", "eth1")], source := .signed "mallory" }
  let n4 := intake ["haelan"] n3
    { kind := "network.Link.state", fields := [("up", "true")], source := .record 99 }
  n4

#eval run1.map (fun r => (r.id, r.kind))

/-! ## Piece 4: the first theorem -/

/-- Adding records at the end never breaks a chain that already leads back. -/
theorem LeadsToSignature.extend {node : Node} {r : Record} (extra : List Record) :
    LeadsToSignature node r → LeadsToSignature (node ++ extra) r := by
  intro h
  induction h with
  | signed hs => exact .signed hs
  | caused hs hf _ ih =>
    refine .caused hs ?_ ih
    simp [Node.find, List.find?_append] at hf ⊢
    simp [hf]

/-- Rule 3 and rule 6 together: on any node the intake can build, every
record leads back to a signature. -/
theorem every_record_leads_back {trusted : List String} {node : Node} :
    Reachable trusted node → ∀ r ∈ node, LeadsToSignature node r := by
  intro h
  induction h with
  | empty => intro r hr; cases hr
  | @step node p _ ih =>
    unfold intake
    split
    · rename_i hadmit
      intro r hr
      simp only [List.mem_append, List.mem_singleton] at hr
      rcases hr with hr | hr
      · exact (ih r hr).extend _
      · subst hr
        cases hs : p.source with
        | signed key => exact .signed (key := key) rfl
        | record id =>
          rw [hs] at hadmit
          simp only [admits, Option.isSome_iff_exists] at hadmit
          obtain ⟨parent, hp⟩ := hadmit
          have hmem : parent ∈ node := List.mem_of_find?_eq_some hp
          refine .caused (id := id) rfl ?_ ((ih parent hmem).extend _)
          simp [Node.find, List.find?_append] at hp ⊢
          simp [hp]
    · exact ih

/-! ## Piece 5: refusals become records

The trusted keys stop being a hidden input. They become the node's first
record, `rules`, signed by a root key given from outside. A refusal's
source is that record; what was asked is kept in its fields. -/

namespace Refusals

/-- How a source looks when kept as a field value. -/
def Source.show : Source → String
  | .signed key => s!"signed {key}"
  | .record id  => s!"record {id}"

/-- The rules record every node starts with. -/
def rules (root : String) (keys : List String) : Record :=
  { id := 1, kind := "rules",
    fields := keys.map (fun k => ("key", k)),
    source := .signed root }

/-- The keys the node trusts, read from its rules record. -/
def trustedKeys (node : Node) : List String :=
  match node.find 1 with
  | some r => (r.fields.filter (fun f => f.1 == "key")).map (·.2)
  | none   => []

def admits (node : Node) : Source → Bool
  | .signed key => (trustedKeys node).contains key
  | .record id  => (node.find id).isSome

def intake (node : Node) (p : Proposal) : Node :=
  if admits node p.source then
    node ++ [{ id := node.length + 1, kind := p.kind,
               fields := p.fields, source := p.source }]
  else
    node ++ [{ id := node.length + 1, kind := "refusal",
               fields := [("kind", p.kind), ("asked", Source.show p.source)],
               source := .record 1 }]

inductive Reachable : Node → Prop where
  | start (root : String) (keys : List String) : Reachable [rules root keys]
  | step {node : Node} (p : Proposal) : Reachable node → Reachable (intake node p)

/-- Every reachable node begins with its rules record. -/
theorem starts_with_rules {node : Node} (h : Reachable node) :
    ∃ root keys rest, node = rules root keys :: rest := by
  induction h with
  | start root keys => exact ⟨root, keys, [], rfl⟩
  | @step node p _ ih =>
    obtain ⟨root, keys, rest, rfl⟩ := ih
    unfold intake
    split
    · exact ⟨root, keys, _, rfl⟩
    · exact ⟨root, keys, _, rfl⟩

theorem every_record_leads_back {node : Node} :
    Reachable node → ∀ r ∈ node, LeadsToSignature node r := by
  intro h
  induction h with
  | start root keys =>
    intro r hr
    simp only [List.mem_singleton] at hr
    subst hr
    exact .signed (key := root) rfl
  | @step node p hreach ih =>
    unfold intake
    split
    · rename_i hadmit
      intro r hr
      simp only [List.mem_append, List.mem_singleton] at hr
      rcases hr with hr | hr
      · exact (ih r hr).extend _
      · subst hr
        cases hs : p.source with
        | signed key => exact .signed (key := key) rfl
        | record id =>
          rw [hs] at hadmit
          simp only [admits, Option.isSome_iff_exists] at hadmit
          obtain ⟨parent, hp⟩ := hadmit
          have hmem : parent ∈ node := List.mem_of_find?_eq_some hp
          refine .caused (id := id) rfl ?_ ((ih parent hmem).extend _)
          simp [Node.find, List.find?_append] at hp ⊢
          simp [hp]
    · intro r hr
      simp only [List.mem_append, List.mem_singleton] at hr
      rcases hr with hr | hr
      · exact (ih r hr).extend _
      · subst hr
        obtain ⟨root, keys, rest, rfl⟩ := starts_with_rules hreach
        refine .caused (id := 1) (parent := rules root keys) rfl ?_ ?_
        · simp [Node.find, rules]
        · exact .signed (key := root) rfl

/-! ### The same run, with refusals kept -/

def run : Node :=
  let n1 := [rules "ceremony" ["haelan"]]
  let n2 := intake n1
    { kind := "network.Link", fields := [("name", "eth0")], source := .signed "haelan" }
  let n3 := intake n2
    { kind := "network.Link.state", fields := [("up", "true")], source := .record 2 }
  let n4 := intake n3
    { kind := "network.Link", fields := [("name", "eth1")], source := .signed "mallory" }
  let n5 := intake n4
    { kind := "network.Link.state", fields := [("up", "true")], source := .record 99 }
  n5

#eval run.map (fun r => (r.id, r.kind, r.fields, Source.show r.source))

end Refusals

/-! ## Piece 6: removal leaves a trace -/

namespace Removal

open Refusals (rules starts_with_rules)

/-! ### First try: a plain delete -/

/-- Delete a record outright. -/
def delete (node : Node) (id : Nat) : Node :=
  node.filter (fun r => r.id != id)

def linkConfig2 : Record :=
  { id := 2, kind := "network.Link", fields := [("name", "eth0")], source := .signed "haelan" }

def linkState3 : Record :=
  { id := 3, kind := "network.Link.state", fields := [("up", "true")], source := .record 2 }

/-- A person's link config, its state, then the config deleted. -/
def afterDelete : Node :=
  delete [rules "ceremony" ["haelan"], linkConfig2, linkState3] 2

/-- The state is still on the node, but no longer leads back. -/
theorem delete_breaks_the_chain :
    linkState3 ∈ afterDelete ∧ ¬ LeadsToSignature afterDelete linkState3 := by
  constructor
  · simp [afterDelete, delete, linkState3, linkConfig2, rules]
  · intro h
    cases h with
    | signed hs => cases hs
    | caused hs hf _ =>
      cases hs
      simp [Node.find, afterDelete, delete, rules, linkConfig2, linkState3] at hf

/-! ### Second try: a removal is a record -/

/-- What someone can ask of the intake. -/
inductive Ask where
  /-- Keep a new record. -/
  | keep (p : Proposal)
  /-- Remove record `id`. The ask carries its own source. -/
  | remove (id : Nat) (source : Source)

def intake (node : Node) : Ask → Node
  | .keep p => Refusals.intake node p
  | .remove id source =>
    if Refusals.admits node source && (node.find id).isSome then
      node ++ [{ id := node.length + 1, kind := "removal",
                 fields := [("removes", toString id)], source := source }]
    else
      node ++ [{ id := node.length + 1, kind := "refusal",
                 fields := [("removes", toString id),
                            ("asked", Refusals.Source.show source)],
                 source := .record 1 }]

inductive Reachable : Node → Prop where
  | start (root : String) (keys : List String) : Reachable [rules root keys]
  | step {node : Node} (a : Ask) : Reachable node → Reachable (intake node a)

/-- Every ask adds exactly one record at the end, and nothing else.
Its source was either admitted by the intake, or it is the rules (record 1). -/
theorem one_new_record (node : Node) (a : Ask) :
    ∃ r, intake node a = node ++ [r] ∧
      (Refusals.admits node r.source = true ∨ r.source = .record 1) := by
  cases a with
  | keep p =>
    simp only [intake, Refusals.intake]
    split
    · exact ⟨_, rfl, .inl ‹_›⟩
    · exact ⟨_, rfl, .inr rfl⟩
  | remove id source =>
    simp only [intake]
    split
    · rename_i hok
      simp only [Bool.and_eq_true] at hok
      exact ⟨_, rfl, .inl hok.1⟩
    · exact ⟨_, rfl, .inr rfl⟩

theorem starts_with_rules' {node : Node} (h : Reachable node) :
    ∃ root keys rest, node = rules root keys :: rest := by
  induction h with
  | start root keys => exact ⟨root, keys, [], rfl⟩
  | @step node a _ ih =>
    obtain ⟨root, keys, rest, rfl⟩ := ih
    obtain ⟨r, he, _⟩ := one_new_record (rules root keys :: rest) a
    exact ⟨root, keys, rest ++ [r], by rw [he]; rfl⟩

/-- A new record whose source the intake admitted leads back. -/
theorem admitted_leads_back {node : Node} {r : Record}
    (ih : ∀ q ∈ node, LeadsToSignature node q) (extra : List Record)
    (hadmit : Refusals.admits node r.source = true) :
    LeadsToSignature (node ++ extra) r := by
  cases hs : r.source with
  | signed key => exact .signed hs
  | record id =>
    rw [hs] at hadmit
    simp only [Refusals.admits, Option.isSome_iff_exists] at hadmit
    obtain ⟨parent, hp⟩ := hadmit
    have hmem : parent ∈ node := List.mem_of_find?_eq_some hp
    refine .caused hs ?_ ((ih parent hmem).extend _)
    simp [Node.find, List.find?_append] at hp ⊢
    simp [hp]

/-- A record whose source is record 1 leads back on a node that starts with rules. -/
theorem rules_sourced_leads_back {root : String} {keys : List String} {rest : List Record}
    {r : Record} (hs : r.source = .record 1) :
    LeadsToSignature (rules root keys :: rest) r := by
  refine .caused (parent := rules root keys) hs ?_ (.signed (key := root) rfl)
  simp [Node.find, rules]

theorem every_record_leads_back {node : Node} :
    Reachable node → ∀ r ∈ node, LeadsToSignature node r := by
  intro h
  induction h with
  | start root keys =>
    intro r hr
    simp only [List.mem_singleton] at hr
    subst hr
    exact .signed (key := root) rfl
  | @step node a hreach ih =>
    obtain ⟨root, keys, rest, hnode⟩ := starts_with_rules' hreach
    obtain ⟨new, he, hsrc⟩ := one_new_record node a
    rw [he]
    intro r hr
    simp only [List.mem_append, List.mem_singleton] at hr
    rcases hr with hr | rfl
    · exact (ih r hr).extend _
    · rcases hsrc with hadmit | hs
      · exact admitted_leads_back ih _ hadmit
      · subst hnode
        exact rules_sourced_leads_back (rest := rest ++ [r]) hs

/-! ### The same delete, as a removal -/

def run : Node :=
  let n1 := [rules "ceremony" ["haelan"]]
  let n2 := intake n1 (.keep { kind := "network.Link", fields := [("name", "eth0")],
                               source := .signed "haelan" })
  let n3 := intake n2 (.keep { kind := "network.Link.state", fields := [("up", "true")],
                               source := .record 2 })
  let n4 := intake n3 (.remove 2 (.signed "haelan"))
  n4

#eval run.map (fun r => (r.id, r.kind, r.fields, Refusals.Source.show r.source))

end Removal

/-! ## Piece 7: what the node holds now -/

namespace Holds

/-- Some removal record on the node names this record. -/
def isRemoved (node : Node) (r : Record) : Bool :=
  node.any fun x => x.kind == "removal" && x.fields.contains ("removes", toString r.id)

/-- What the node holds now: every record not removed. The full list
stays as the history. -/
def holds (node : Node) : Node :=
  node.filter fun r => !isRemoved node r

#eval (holds Removal.run).map (fun r => (r.id, r.kind, Refusals.Source.show r.source))

/-- After the removal, the node still holds the link's state, and within
what it holds, the state no longer leads back. -/
theorem held_state_does_not_lead_back :
    Removal.linkState3 ∈ holds Removal.run ∧
    ¬ LeadsToSignature (holds Removal.run) Removal.linkState3 := by
  have hrun : holds Removal.run =
      [Refusals.rules "ceremony" ["haelan"], Removal.linkState3,
       { id := 4, kind := "removal", fields := [("removes", "2")], source := .signed "haelan" }] := by
    decide +kernel
  rw [hrun]
  constructor
  · simp
  · intro h
    cases h with
    | signed hs => cases hs
    | caused hs hf _ =>
      cases hs
      simp [Node.find, Refusals.rules, Removal.linkState3] at hf

/-! ## Piece 8: the writer removes them after -/

/-- The node is settled when everything it holds leads back to a
signature within what it holds. -/
def Settled (node : Node) : Prop :=
  ∀ r ∈ holds node, LeadsToSignature (holds node) r

/-- Any record on the node can be found by its id. -/
theorem find_isSome {node : Node} {x : Record} (hx : x ∈ node) :
    (node.find x.id).isSome = true := by
  simp only [Node.find, List.find?_isSome]
  exact ⟨x, hx, by simp⟩

/-- The follow-up: if removal record `m` is on the node, the writer of a
record `r` standing on what `m` removed can ask to remove `r`, citing `m`.
The intake admits it, and the node no longer holds `r`. -/
theorem follow_up_clears {node : Node} {r m : Record}
    (hm : m ∈ node) (hr : r ∈ node) :
    r ∉ holds (Removal.intake node (.remove r.id (.record m.id))) := by
  have hok : (Refusals.admits node (.record m.id) && (node.find r.id).isSome) = true := by
    simp [Refusals.admits, find_isSome hm, find_isSome hr]
  simp only [Removal.intake, hok, ite_true, holds, List.mem_filter, isRemoved]
  simp

/-- The run from piece 6, then the follow-up: record 3's writer removes it,
citing removal record 4. -/
def followUp : Node :=
  Removal.intake Removal.run (.remove 3 (.record 4))

#eval (holds followUp).map (fun r => (r.id, r.kind, r.fields, Refusals.Source.show r.source))

/-- Before the follow-up the node is not settled; after it, it is. -/
theorem settles_after_follow_up : ¬ Settled Removal.run ∧ Settled followUp := by
  constructor
  · intro h
    exact held_state_does_not_lead_back.2 (h _ held_state_does_not_lead_back.1)
  · have hheld : holds followUp =
        [Refusals.rules "ceremony" ["haelan"],
         { id := 4, kind := "removal", fields := [("removes", "2")], source := .signed "haelan" },
         { id := 5, kind := "removal", fields := [("removes", "3")], source := .record 4 }] := by
      decide +kernel
    intro r hr
    rw [hheld] at hr ⊢
    simp only [List.mem_cons, List.not_mem_nil, or_false] at hr
    rcases hr with rfl | rfl | rfl
    · exact .signed (key := "ceremony") rfl
    · exact .signed (key := "haelan") rfl
    · exact .caused (id := 4)
        (parent := { id := 4, kind := "removal", fields := [("removes", "2")],
                     source := .signed "haelan" })
        rfl (by decide +kernel) (.signed (key := "haelan") rfl)

end Holds

/-! ## Piece 9: each part holds only what it was given -/

namespace Parts

open Holds (holds)

/-- A grant is a record: part `part` may write records of kind `kind`.
It counts only while the node holds it, so removing it takes it away. -/
def granted (node : Node) (part kind : String) : Bool :=
  (holds node).any fun g =>
    g.kind == "grant" && g.fields.contains ("part", part) && g.fields.contains ("kind", kind)

/-- The intake's check on a new record. A person writes as their own
trusted key. A part writes only a kind it was given, and only from a
source that is on the node. -/
def permits (node : Node) (writer kind : String) : Source → Bool
  | .signed key => writer == key && (Refusals.trustedKeys node).contains key
  | .record id  => (node.find id).isSome && granted node writer kind

inductive Ask where
  | keep (p : Proposal)
  /-- `writer` asks to remove record `id`. -/
  | remove (id : Nat) (source : Source) (writer : String)

def refusal (node : Node) (writer : String) (fields : List (String × String)) : Record :=
  { id := node.length + 1, kind := "refusal",
    fields := ("asked-by", writer) :: fields, source := .record 1, writer := "intake" }

/-- A removal is admitted only from the record's own writer. -/
def intake (node : Node) : Ask → Node
  | .keep p =>
    if permits node p.writer p.kind p.source then
      node ++ [{ id := node.length + 1, kind := p.kind, fields := p.fields,
                 source := p.source, writer := p.writer }]
    else
      node ++ [refusal node p.writer [("kind", p.kind)]]
  | .remove id source writer =>
    match node.find id with
    | some target =>
      if Refusals.admits node source && target.writer == writer then
        node ++ [{ id := node.length + 1, kind := "removal",
                   fields := [("removes", toString id)], source := source, writer := writer }]
      else
        node ++ [refusal node writer [("removes", toString id)]]
    | none => node ++ [refusal node writer [("removes", toString id)]]

/-- Rule 2, one step: a part that was not given a kind gets a refusal,
whatever it asks. -/
theorem not_given_is_refused {node : Node} {p : Proposal} {id : Nat}
    (hsrc : p.source = .record id) (hnot : granted node p.writer p.kind = false) :
    intake node (.keep p) = node ++ [refusal node p.writer [("kind", p.kind)]] := by
  simp [intake, permits, hsrc, hnot]

/-- And a removal from anyone but the record's writer gets a refusal. -/
theorem only_writer_removes {node : Node} {id : Nat} {source : Source}
    {writer : String} {target : Record}
    (hfind : node.find id = some target) (hother : target.writer ≠ writer) :
    intake node (.remove id source writer) =
      node ++ [refusal node writer [("removes", toString id)]] := by
  simp [intake, hfind, hother]

/-! ### Example run -/

def run : List Ask :=
  [ .keep { kind := "grant", fields := [("part", "network"), ("kind", "network.Link.state")],
            source := .signed "haelan", writer := "haelan" },
    .keep { kind := "network.Link", fields := [("name", "eth0")],
            source := .signed "haelan", writer := "haelan" },
    .keep { kind := "network.Link.state", fields := [("up", "true")],
            source := .record 3, writer := "network" },
    .keep { kind := "network.Link.state", fields := [("up", "false")],
            source := .record 3, writer := "storage" },
    .remove 3 (.signed "haelan") "haelan",
    .remove 4 (.record 6) "storage",
    .remove 4 (.record 6) "network" ]

def start : Node := [{ Refusals.rules "ceremony" ["haelan"] with writer := "ceremony" }]

def final : Node := run.foldl intake start

#eval final.map (fun r => (r.id, r.writer, r.kind, r.fields, Refusals.Source.show r.source))
#eval (holds final).map (fun r => (r.id, r.kind))

/-! ## Piece 10: a hole Lean found in piece 9

`only_writer_removes` checks removals that come in as `remove`. But `holds`
treats ANY record of kind "removal" as a removal, and `keep` does not stop
anyone proposing one. So a person can remove the network part's record by
keeping a "removal" record directly. -/

def bypass : Node :=
  intake (run.take 3 |>.foldl intake start)
    (.keep { kind := "removal", fields := [("removes", "4")],
             source := .signed "haelan", writer := "haelan" })

/-- Record 4 was written by `network`; after the person's kept "removal",
the node no longer holds it. -/
theorem removal_bypass :
    (run.take 3 |>.foldl intake start).find 4 =
      some { id := 4, kind := "network.Link.state", fields := [("up", "true")],
             source := .record 3, writer := "network" } ∧
    (holds bypass).all (fun r => r.id != 4) = true := by
  constructor <;> decide +kernel

end Parts


/-! ## Piece 11: the whole ring

Everything the intake decides with is a record, and every proposal, of
every kind, goes through ONE check. A removal is just a proposal of kind
"removal", so the hole in piece 10 cannot open: the check is chosen by
the record's kind, not by how it was asked.

The node starts with one record, `rules`, given from outside: the root
that signed it, the trusted keys, and the measurer's key. Nothing on the
ring produces these (the point round 10 made). -/

namespace Whole

open Holds (holds)

/-! ### Reading the rules record -/

/-- Values of field `name` in record 1, the rules. -/
def rulesField (node : Node) (name : String) : List String :=
  match node.find 1 with
  | some r => (r.fields.filter (fun f => f.1 == name)).map (·.2)
  | none   => []

def trusted (node : Node) (key : String) : Bool := (rulesField node "key").contains key
def isMeasurer (node : Node) (key : String) : Bool := (rulesField node "measurer").contains key

/-- Holds a record of `kind` whose fields include all of `fs`. -/
def holdsWith (node : Node) (kind : String) (fs : List (String × String)) : Bool :=
  (holds node).any fun g => g.kind == kind && fs.all (g.fields.contains ·)

/-! ### What each rule asks of a part -/

/-- Rule 5: what runs is measured. The part is running only while the node
holds a measurement of it by the measurer, and a release signed by a
trusted key that names the same hash. -/
def running (node : Node) (part : String) : Bool :=
  (holds node).any fun m =>
    m.kind == "measurement" && m.fields.contains ("part", part) &&
    (match m.source with | .signed k => isMeasurer node k | _ => false) &&
    (m.fields.find? (·.1 == "hash")).any fun h =>
      (holds node).any fun rel =>
        rel.kind == "release" && rel.fields.contains ("part", part) &&
        rel.fields.contains h &&
        (match rel.source with | .signed k => trusted node k | _ => false)

/-- Rule 1: each part describes itself. The part's own description names
the kinds it writes. -/
def describes (node : Node) (part kind : String) : Bool :=
  holdsWith node "description" [("part", part), ("kind", kind)] &&
  (holds node).any fun d => d.kind == "description" && d.writer == part

/-- Some part describes this kind. -/
def described (node : Node) (kind : String) : Bool :=
  (holds node).any fun d =>
    d.kind == "description" && d.fields.contains ("kind", kind) &&
    d.fields.contains ("part", d.writer)

/-- Rule 2: each part holds only what it was given. -/
def granted (node : Node) (part kind : String) : Bool :=
  holdsWith node "grant" [("part", part), ("kind", kind)]

/-- A person: a trusted key, writing as itself. -/
def byPerson (node : Node) (r : Record) : Bool :=
  match r.source with
  | .signed k => trusted node k && r.writer == k
  | .record _ => false

/-- A part, acting on a record the node has. -/
def byPart (node : Node) (r : Record) : Bool :=
  match r.source with
  | .signed _ => false
  | .record id => (node.find id).isSome

/-- The kinds that say what a part is given or what should run. Only a
person writes them: this is where 6 meets 1. -/
def personKinds : List String := ["grant", "release"]

/-! ### The one check -/

def check (node : Node) (r : Record) : Bool :=
  if r.kind == "rules" || r.kind == "refusal" then false
  else if r.kind == "measurement" then
    match r.source with
    | .signed k => isMeasurer node k && r.writer == k
    | .record _ => false
  else if r.kind == "removal" then
    (byPerson node r || byPart node r) &&
    (holds node).any fun t => r.fields == [("removes", toString t.id)] && t.writer == r.writer
  else if personKinds.contains r.kind then
    byPerson node r
  else if r.kind == "description" then
    byPart node r && running node r.writer && r.fields.contains ("part", r.writer)
  else
    (byPerson node r && described node r.kind) ||
    (byPart node r && running node r.writer &&
      describes node r.writer r.kind && granted node r.writer r.kind)

def refusal (node : Node) (p : Proposal) : Record :=
  { id := node.length + 1, kind := "refusal",
    fields := [("asked-by", p.writer), ("kind", p.kind)],
    source := .record 1, writer := "intake" }

def candidate (node : Node) (p : Proposal) : Record :=
  { id := node.length + 1, kind := p.kind, fields := p.fields,
    source := p.source, writer := p.writer }

/-- Rule 3: the one way in. -/
def intake (node : Node) (p : Proposal) : Node :=
  if check node (candidate node p) then node ++ [candidate node p]
  else node ++ [refusal node p]

def rules (root : String) (keys : List String) (measurer : String) : Record :=
  { id := 1, kind := "rules",
    fields := ("measurer", measurer) :: keys.map (fun k => ("key", k)),
    source := .signed root, writer := "ceremony" }

inductive Reachable : Node → Prop where
  | start (root : String) (keys : List String) (measurer : String) :
      Reachable [rules root keys measurer]
  | step {node : Node} (p : Proposal) : Reachable node → Reachable (intake node p)

/-! ### Rule 4: everything is data

There is nothing to prove here beyond the types: `check` and `intake` take
the node's records and the proposal, and nothing else. In piece 3 the
trusted keys were a separate input; since piece 5 they are a record. -/

/-! ### Facts about one step -/

theorem one_new_record (node : Node) (p : Proposal) :
    ∃ r, intake node p = node ++ [r] ∧
      ((r = candidate node p ∧ check node r = true) ∨ r = refusal node p) := by
  unfold intake
  split
  · exact ⟨_, rfl, .inl ⟨rfl, ‹_›⟩⟩
  · exact ⟨_, rfl, .inr rfl⟩

theorem starts_with_rules {node : Node} (h : Reachable node) :
    ∃ root keys measurer rest, node = rules root keys measurer :: rest := by
  induction h with
  | start root keys measurer => exact ⟨root, keys, measurer, [], rfl⟩
  | @step node p _ ih =>
    obtain ⟨root, keys, measurer, rest, rfl⟩ := ih
    obtain ⟨r, he, _⟩ := one_new_record (rules root keys measurer :: rest) p
    exact ⟨root, keys, measurer, rest ++ [r], by rw [he]; rfl⟩

/-- Whatever the check admits has a signed source, or a source on the node. -/
theorem check_source {node : Node} {r : Record} (h : check node r = true) :
    (∃ k, r.source = .signed k) ∨ (∃ id, r.source = .record id ∧ (node.find id).isSome) := by
  cases hs : r.source with
  | signed k => exact .inl ⟨k, rfl⟩
  | record id =>
    right
    refine ⟨id, rfl, ?_⟩
    simp only [check, byPerson, byPart, hs] at h
    split at h
    · simp at h
    split at h
    · simp at h
    split at h
    · simp only [Bool.false_or, Bool.and_eq_true] at h; exact h.1
    split at h
    · simp at h
    split at h
    · simp only [Bool.and_eq_true] at h; exact h.1.1
    · simp only [Bool.false_and, Bool.false_or, Bool.and_eq_true] at h; exact h.1.1.1

/-! ### Rule 6 over every history -/

theorem every_record_leads_back {node : Node} :
    Reachable node → ∀ r ∈ node, LeadsToSignature node r := by
  intro h
  induction h with
  | start root keys measurer =>
    intro r hr
    simp only [List.mem_singleton] at hr
    subst hr
    exact .signed (key := root) rfl
  | @step node p hreach ih =>
    obtain ⟨root, keys, measurer, rest, hnode⟩ := starts_with_rules hreach
    obtain ⟨new, he, hnew⟩ := one_new_record node p
    rw [he]
    intro r hr
    simp only [List.mem_append, List.mem_singleton] at hr
    rcases hr with hr | rfl
    · exact (ih r hr).extend _
    · rcases hnew with ⟨-, hc⟩ | rfl
      · rcases check_source hc with ⟨k, hs⟩ | ⟨id, hs, hsome⟩
        · exact .signed hs
        · obtain ⟨parent, hp⟩ := Option.isSome_iff_exists.mp hsome
          have hmem : parent ∈ node := List.mem_of_find?_eq_some hp
          refine .caused hs ?_ ((ih parent hmem).extend _)
          simp [Node.find, List.find?_append] at hp ⊢
          simp [hp]
      · subst hnode
        refine .caused (id := 1) (parent := rules root keys measurer) rfl ?_
          (.signed (key := root) rfl)
        simp [Node.find, rules]

/-! ### Every record was admitted by the node as it was then

`Admitted before r` says: `r` passed the one check against the records
that came before it, or it is the intake's own refusal. -/

def Admitted (before : Node) (r : Record) : Prop :=
  check before r = true ∨ (r.kind = "refusal" ∧ r.writer = "intake" ∧ r.source = .record 1)

theorem every_record_admitted {node : Node} (h : Reachable node) :
    ∀ (i : Nat) (hi : i < node.length), 0 < i → Admitted (node.take i) node[i] := by
  induction h with
  | start root keys measurer =>
    intro i hi hpos
    simp at hi; omega
  | @step node p hreach ih =>
    obtain ⟨new, he, hnew⟩ := one_new_record node p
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
      rcases hnew with ⟨rfl, hc⟩ | rfl
      · exact .inl hc
      · exact .inr ⟨rfl, rfl, rfl⟩

/-! ### What that gives, rule by rule -/

/-- Rules 1, 2 and 5 together: any record a part wrote from another record
(other than a removal or its own description) was written while the part
was running against a signed release, described that kind itself, and had
been given it. -/
theorem part_writes_within_the_rules {before : Node} {r : Record} {id : Nat}
    (ha : Admitted before r) (hs : r.source = .record id)
    (hk : r.kind ∉ ["rules", "refusal", "measurement", "removal", "grant", "release",
                     "description"]) :
    running before r.writer = true ∧ describes before r.writer r.kind = true ∧
      granted before r.writer r.kind = true := by
  simp only [List.mem_cons, List.not_mem_nil, or_false, not_or] at hk
  obtain ⟨h1, h2, h3, h4, h5, h6, h7⟩ := hk
  rcases ha with hc | ⟨hk', -, -⟩
  · have e1 : (r.kind == "rules") = false := by simp [h1]
    have e2 : (r.kind == "refusal") = false := by simp [h2]
    have e3 : (r.kind == "measurement") = false := by simp [h3]
    have e4 : (r.kind == "removal") = false := by simp [h4]
    have e5 : personKinds.contains r.kind = false := by simp [personKinds, h5, h6]
    have e7 : (r.kind == "description") = false := by simp [h7]
    simp only [check, e1, e2, e3, e4, e5, e7, Bool.or_self, Bool.false_eq_true,
      ite_false, byPerson, byPart, hs, Bool.false_and, Bool.false_or,
      Bool.and_eq_true] at hc
    exact ⟨hc.1.1.2, hc.1.2, hc.2⟩
  · exact absurd hk' h2

/-- The ring closes only through a person's signature: every grant or
release on the node was signed by a key the node trusted when it came in.
A finding can be the reason for one; it can never be one. -/
theorem ring_closes_through_a_signature {before : Node} {r : Record}
    (ha : Admitted before r) (hk : r.kind = "grant" ∨ r.kind = "release") :
    ∃ k, r.source = .signed k ∧ trusted before k = true ∧ r.writer = k := by
  have e1 : (r.kind == "rules") = false := by rcases hk with h | h <;> simp [h]
  have e2 : (r.kind == "refusal") = false := by rcases hk with h | h <;> simp [h]
  have e3 : (r.kind == "measurement") = false := by rcases hk with h | h <;> simp [h]
  have e4 : (r.kind == "removal") = false := by rcases hk with h | h <;> simp [h]
  have e5 : personKinds.contains r.kind = true := by
    rcases hk with h | h <;> simp [h, personKinds]
  rcases ha with hc | ⟨hk', -, -⟩
  · simp only [check, e1, e2, e3, e4, e5, Bool.or_self, Bool.false_eq_true,
      ite_false, ite_true] at hc
    cases hs : r.source with
    | signed k =>
      simp only [byPerson, hs, Bool.and_eq_true, beq_iff_eq] at hc
      exact ⟨k, rfl, hc.1, hc.2⟩
    | record id => simp [byPerson, hs] at hc
  · rcases hk with h | h <;> rw [h] at hk' <;> exact absurd hk' (by decide)

/-- Only the measurer measures. -/
theorem only_the_measurer_measures {before : Node} {r : Record}
    (ha : Admitted before r) (hk : r.kind = "measurement") :
    ∃ k, r.source = .signed k ∧ isMeasurer before k = true := by
  rcases ha with hc | ⟨hk', -, -⟩
  · simp only [check, hk] at hc
    simp at hc
    cases hs : r.source with
    | signed k =>
      simp only [hs, Bool.and_eq_true] at hc
      exact ⟨k, rfl, hc.1⟩
    | record id => simp [hs] at hc
  · rw [hk] at hk'; exact absurd hk' (by decide)

/-- And the hole from piece 10 is closed: a removal names a held record
whose writer is the remover. -/
theorem removal_only_by_writer {before : Node} {r : Record}
    (ha : Admitted before r) (hk : r.kind = "removal") :
    ∃ t ∈ holds before, r.fields = [("removes", toString t.id)] ∧ t.writer = r.writer := by
  rcases ha with hc | ⟨hk', -, -⟩
  · simp only [check, hk] at hc
    simp at hc
    obtain ⟨-, t, ht, hf, hw⟩ := hc
    exact ⟨t, ht, hf, hw⟩
  · rw [hk] at hk'; exact absurd hk' (by decide)

/-! ### Made of what it makes

Everything the check reads (grants, releases, measurements, descriptions,
config) is a record, and every record after the first was made by the
same check. The one thing the node did not make is its first record, the
rules, given from outside at the start. -/
theorem made_of_what_it_makes {node : Node} (h : Reachable node) :
    (∃ root keys measurer rest, node = rules root keys measurer :: rest) ∧
    ∀ (i : Nat) (hi : i < node.length), 0 < i → Admitted (node.take i) node[i] :=
  ⟨starts_with_rules h, every_record_admitted h⟩

/-! ### A run through the whole ring -/

def asks : List Proposal :=
  [ { kind := "release", fields := [("part", "network"), ("hash", "abc")],
      source := .signed "haelan", writer := "haelan" },
    { kind := "grant", fields := [("part", "network"), ("kind", "network.Link.state")],
      source := .signed "haelan", writer := "haelan" },
    { kind := "measurement", fields := [("part", "network"), ("hash", "abc")],
      source := .signed "tpm", writer := "tpm" },
    { kind := "description",
      fields := [("part", "network"), ("kind", "network.Link"), ("kind", "network.Link.state")],
      source := .record 4, writer := "network" },
    { kind := "network.Link", fields := [("name", "eth0")],
      source := .signed "haelan", writer := "haelan" },
    { kind := "network.Link.state", fields := [("up", "true")],
      source := .record 6, writer := "network" },
    { kind := "network.Link.state", fields := [("up", "false")],
      source := .record 6, writer := "storage" },
    { kind := "removal", fields := [("removes", "7")],
      source := .signed "haelan", writer := "haelan" },
    { kind := "measurement", fields := [("part", "rogue"), ("hash", "xyz")],
      source := .signed "tpm", writer := "tpm" },
    { kind := "description", fields := [("part", "rogue"), ("kind", "network.Link.state")],
      source := .record 10, writer := "rogue" },
    { kind := "grant", fields := [("part", "network"), ("kind", "grant")],
      source := .record 7, writer := "network" } ]

def final : Node := asks.foldl intake [rules "ceremony" ["haelan"] "tpm"]

#eval final.map (fun r => (r.id, r.writer, r.kind, r.fields, Refusals.Source.show r.source))

end Whole
