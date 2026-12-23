-- SPDX-License-Identifier: MPL-2.0

import Ring

/-! The agent's cage. -/

/-! ## Pieces 15 to 17: the agent's cage

The agent is a model whose behavior we do not trust. So the Lean ring
does not describe what it does: the agent may ask for ANY act, in any
order, as often as it likes. The theorems hold for every one of them. -/

namespace Cage

open Holds (holds)
open Whole (trusted)

/-! ### Piece 15: who may do what, as records -/

/-- Signed by a key the node trusts. -/
def signedByTrusted (node : Node) (r : Record) : Bool :=
  match r.source with
  | .signed k => trusted node k
  | .record _ => false

/-- The node holds a record of this kind, with these fields, signed by a
trusted key. -/
def holdsSigned (node : Node) (kind : String) (fs : List (String × String)) : Bool :=
  (holds node).any fun g => g.kind == kind && fs.all (g.fields.contains ·) && signedByTrusted node g

/-- A person may use `letter` (r, w or x) on `kind`. -/
def personMay (node : Node) (key letter kind : String) : Bool :=
  holdsSigned node "permission" [("holder", key), ("letter", letter), ("kind", kind)]

/-- The agent's own signed document allows `letter` on `kind`. -/
def documentAllows (node : Node) (agent letter kind : String) : Bool :=
  holdsSigned node "agent" [("name", agent), ("permission", letter ++ ":" ++ kind)]

/-- The node offers an intent of this kind as a tool. -/
def offered (node : Node) (kind : String) : Bool :=
  (holds node).any fun t => t.kind == "tool" && t.fields.contains ("kind", kind)

/-- What the agent can ask for. Every act it could ever want is here,
including the ones it must never get. -/
inductive Act where
  | read    (kind : String)
  | tool    (kind : String) (fields : List (String × String))
  | propose (kind : String) (fields : List (String × String))
  | write   (kind : String) (fields : List (String × String))
  | fire    (reflex : Nat)

/-- Everything that can happen on the node. -/
inductive Step where
  /-- A person signs a record (a permission, an agent document, a reflex, an ask). -/
  | sign    (key : String) (kind : String) (fields : List (String × String))
  /-- The agent, running for the ask `ask`, asks for `act`. -/
  | agent   (ask : Nat) (act : Act)
  /-- A person signs what a proposal suggests. -/
  | approve (key : String) (proposal : Nat)
  /-- The regulator acts for a signed reflex. -/
  | regulate (reflex : Nat)
  /-- A part of the node offers an intent as a tool. -/
  | offer   (part : String) (kind : String)

def refusal (node : Node) (who : String) : Record :=
  { id := node.length + 1, kind := "refusal", fields := [("asked-by", who)],
    source := .record 1, writer := "intake" }

def add (node : Node) (r : Record) : Node := node ++ [r]

/-- The held, signed ask with this id: who asked, and which agent. -/
def askOf (node : Node) (id : Nat) : Option (String × String) :=
  match node.find id with
  | some a =>
    if a.kind == "ask" && (holds node).contains a then
      match a.source, a.fields.lookup "agent" with
      | .signed k, some agent => if trusted node k then some (k, agent) else none
      | _, _ => none
    else none
  | none => none

/-! ### Piece 16: the cage

One function decides every step. The agent's acts:
* read: allowed only if the asker AND the document allow `r`; leaves the node as it was;
* tool: runs only if the node offers it, the asker holds `x`, and the document allows `x`;
* propose: kept as an inert `proposal` record, never as the thing proposed;
* write and fire: always refused. -/

def step (node : Node) : Step → Node
  | .sign key kind fields =>
    if trusted node key && kind != "proposal" && kind != "refusal" && kind != "rules" then
      add node { id := node.length + 1, kind := kind, fields := fields,
                 source := .signed key, writer := key }
    else add node (refusal node key)
  | .agent ask act =>
    match askOf node ask with
    | none => add node (refusal node "agent")
    | some (asker, agent) =>
      let who := "agent/" ++ agent
      match act with
      | .read kind =>
        if personMay node asker "r" kind && documentAllows node agent "r" kind then node
        else add node (refusal node who)
      | .tool kind fields =>
        if offered node kind && personMay node asker "x" kind &&
            documentAllows node agent "x" kind then
          add node { id := node.length + 1, kind := kind,
                     fields := ("requester", asker) :: fields,
                     source := .record ask, writer := who }
        else add node (refusal node who)
      | .propose kind fields =>
        add node { id := node.length + 1, kind := "proposal",
                   fields := ("kind", kind) :: fields,
                   source := .record ask, writer := who }
      | .write _ _ => add node (refusal node who)
      | .fire _ => add node (refusal node who)
  | .approve key pid =>
    match node.find pid with
    | some p =>
      if trusted node key && p.kind == "proposal" && (holds node).contains p then
        match p.fields with
        | ("kind", kind) :: fields =>
          if kind != "proposal" && kind != "refusal" && kind != "rules" then
          add node { id := node.length + 1, kind := kind,
                     fields := ("because", toString pid) :: fields,
                     source := .signed key, writer := key }
          else add node (refusal node key)
        | _ => add node (refusal node key)
      else add node (refusal node key)
    | none => add node (refusal node key)
  | .regulate rid =>
    match node.find rid with
    | some x =>
      match x.source, x.fields.lookup "intent" with
      | .signed k, some kind =>
        if x.kind == "reflex" && (holds node).contains x && trusted node k &&
            personMay node k "x" kind then
          add node { id := node.length + 1, kind := kind,
                     fields := [("requester", toString rid)],
                     source := .record rid, writer := "responder" }
        else add node (refusal node "responder")
      | _, _ => add node (refusal node "responder")
    | none => add node (refusal node "responder")
  | .offer part kind =>
    add node { id := node.length + 1, kind := "tool", fields := [("kind", kind)],
               source := .record 1, writer := part }

inductive Reachable : Node → Prop where
  | start (root : String) (keys : List String) (measurer : String) :
      Reachable [Whole.rules root keys measurer]
  | step {node : Node} (s : Step) : Reachable node → Reachable (step node s)

/-! ### Piece 17: what every record the agent ever wrote can be

`ByAgent before r` names the only two things the agent can leave on the
node: an inert proposal, or a tool run inside both permissions. -/

def ByAgent (before : Node) (r : Record) : Prop :=
  ∃ ask asker agent, askOf before ask = some (asker, agent) ∧
    r.writer = "agent/" ++ agent ∧ r.source = .record ask ∧
    (r.kind = "proposal" ∨
     (offered before r.kind = true ∧ personMay before asker "x" r.kind = true ∧
       documentAllows before agent "x" r.kind = true ∧
       r.fields.head? = some ("requester", asker)))

/-- Every record a step can add, sorted by who wrote it. -/
def Explained (before : Node) (r : Record) : Prop :=
  -- the intake's refusal
  (r.kind = "refusal" ∧ r.writer = "intake" ∧ r.source = .record 1) ∨
  -- a person's signature (including approving a proposal)
  (∃ k, r.source = .signed k ∧ r.writer = k ∧ trusted before k = true ∧
     r.kind ≠ "proposal") ∨
  -- the agent
  ByAgent before r ∨
  -- the regulator, for a held reflex signed by someone holding x
  (r.writer = "responder" ∧ ∃ rid x k, r.source = .record rid ∧
     before.find rid = some x ∧ x.kind = "reflex" ∧ x.source = .signed k ∧
     trusted before k = true ∧ personMay before k "x" r.kind = true) ∨
  -- a part offering a tool
  (r.kind = "tool" ∧ r.source = .record 1)

theorem step_explained (node : Node) (s : Step) :
    step node s = node ∨ ∃ r, step node s = node ++ [r] ∧ Explained node r := by
  cases s with
  | sign key kind fields =>
    right
    simp only [step]
    split
    · rename_i h
      simp only [Bool.and_eq_true, bne_iff_ne, ne_eq] at h
      refine ⟨_, rfl, .inr (.inl ⟨key, rfl, rfl, h.1.1.1, h.1.1.2⟩)⟩
    · exact ⟨_, rfl, .inl ⟨rfl, rfl, rfl⟩⟩
  | agent ask act =>
    simp only [step]
    split
    · exact .inr ⟨_, rfl, .inl ⟨rfl, rfl, rfl⟩⟩
    · rename_i asker agent hask
      cases act with
      | read kind =>
        simp only
        split
        · exact .inl rfl
        · exact .inr ⟨_, rfl, .inl ⟨rfl, rfl, rfl⟩⟩
      | tool kind fields =>
        simp only
        split
        · rename_i h
          simp only [Bool.and_eq_true] at h
          exact .inr ⟨_, rfl, .inr (.inr (.inl ⟨ask, asker, agent, hask, rfl, rfl,
            .inr ⟨h.1.1, h.1.2, h.2, rfl⟩⟩))⟩
        · exact .inr ⟨_, rfl, .inl ⟨rfl, rfl, rfl⟩⟩
      | propose kind fields =>
        exact .inr ⟨_, rfl, .inr (.inr (.inl ⟨ask, asker, agent, hask, rfl, rfl, .inl rfl⟩))⟩
      | write kind fields => exact .inr ⟨_, rfl, .inl ⟨rfl, rfl, rfl⟩⟩
      | fire reflex => exact .inr ⟨_, rfl, .inl ⟨rfl, rfl, rfl⟩⟩
  | approve key pid =>
    right
    simp only [step]
    split
    · rename_i p hp
      split
      · rename_i h
        simp only [Bool.and_eq_true, beq_iff_eq] at h
        split
        · split
          · rename_i hk
            simp only [Bool.and_eq_true, bne_iff_ne, ne_eq] at hk
            exact ⟨_, rfl, .inr (.inl ⟨key, rfl, rfl, h.1.1, hk.1.1⟩)⟩
          · exact ⟨_, rfl, .inl ⟨rfl, rfl, rfl⟩⟩
        · exact ⟨_, rfl, .inl ⟨rfl, rfl, rfl⟩⟩
      · exact ⟨_, rfl, .inl ⟨rfl, rfl, rfl⟩⟩
    · exact ⟨_, rfl, .inl ⟨rfl, rfl, rfl⟩⟩
  | regulate rid =>
    right
    simp only [step]
    split
    · rename_i x hx
      split
      · rename_i k kind hs hi
        split
        · rename_i h
          simp only [Bool.and_eq_true, beq_iff_eq] at h
          exact ⟨_, rfl, .inr (.inr (.inr (.inl ⟨rfl, rid, x, k, rfl, hx, h.1.1.1, hs,
            h.1.2, h.2⟩)))⟩
        · exact ⟨_, rfl, .inl ⟨rfl, rfl, rfl⟩⟩
      · exact ⟨_, rfl, .inl ⟨rfl, rfl, rfl⟩⟩
    · exact ⟨_, rfl, .inl ⟨rfl, rfl, rfl⟩⟩
  | offer part kind =>
    exact .inr ⟨_, rfl, .inr (.inr (.inr (.inr ⟨rfl, rfl⟩)))⟩

/-! ### Over every history -/

theorem starts_with_rules {node : Node} (h : Reachable node) :
    ∃ root keys measurer rest, node = Whole.rules root keys measurer :: rest := by
  induction h with
  | start root keys measurer => exact ⟨root, keys, measurer, [], rfl⟩
  | @step node s _ ih =>
    obtain ⟨root, keys, measurer, rest, rfl⟩ := ih
    rcases step_explained (Whole.rules root keys measurer :: rest) s with he | ⟨r, he, _⟩
    · exact ⟨root, keys, measurer, rest, he⟩
    · exact ⟨root, keys, measurer, rest ++ [r], by rw [he]; rfl⟩

/-- Every record after the first is explained by the node as it was just
before it came in. Whatever the agent asked for, in whatever order. -/
theorem every_record_explained {node : Node} (h : Reachable node) :
    ∀ (i : Nat) (hi : i < node.length), 0 < i → Explained (node.take i) node[i] := by
  induction h with
  | start root keys measurer =>
    intro i hi hpos
    simp at hi; omega
  | @step node s hreach ih =>
    rcases step_explained node s with he | ⟨new, he, hnew⟩
    · rw [he]; exact ih
    · rw [he]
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
        exact hnew

/-! ### The cage, as four theorems about any record on any history

Each takes `before` (the node just before the record came in), which
`every_record_explained` supplies for every record. -/

/-- 1. Everything that came from an ask is the agent's, and the agent's
is only ever an inert proposal or a tool run allowed by the node, the
asker AND the agent's own signed document. -/
theorem from_an_ask_is_caged {before : Node} {r x : Record} {a : Nat}
    (hstart : ∃ root keys measurer rest, before = Whole.rules root keys measurer :: rest)
    (he : Explained before r) (hs : r.source = .record a) (hx : before.find a = some x)
    (hask : x.kind = "ask") : ByAgent before r := by
  obtain ⟨root, keys, measurer, rest, rfl⟩ := hstart
  have h1 : Node.find (Whole.rules root keys measurer :: rest) 1 =
      some (Whole.rules root keys measurer) := by simp [Node.find, Whole.rules]
  rcases he with ⟨-, -, h⟩ | ⟨k, h, -⟩ | hb | ⟨-, rid, y, k, h, hy, hy2, -⟩ | ⟨-, h⟩
  · rw [hs] at h; cases h; rw [h1] at hx; cases hx; simp [Whole.rules] at hask
  · rw [hs] at h; cases h
  · exact hb
  · rw [hs] at h; cases h; rw [hy] at hx; cases hx; rw [hy2] at hask; exact absurd hask (by decide)
  · rw [hs] at h; cases h; rw [h1] at hx; cases hx; simp [Whole.rules] at hask

/-- 2. A tool the agent ran was offered by the node, held with x by the
person who asked, and allowed with x by the agent's signed document. -/
theorem tool_within_both {before : Node} {r : Record} (hb : ByAgent before r)
    (hk : r.kind ≠ "proposal") :
    ∃ ask asker agent, askOf before ask = some (asker, agent) ∧
      offered before r.kind = true ∧ personMay before asker "x" r.kind = true ∧
      documentAllows before agent "x" r.kind = true := by
  obtain ⟨ask, asker, agent, hask, -, -, hp | ⟨ho, hm, hd, -⟩⟩ := hb
  · exact absurd hp hk
  · exact ⟨ask, asker, agent, hask, ho, hm, hd⟩

/-- 3. Only the regulator acts for a reflex, and only for one a trusted
person signed while holding x on what it does. -/
theorem only_regulator_acts_for_reflex {before : Node} {r x : Record} {rid : Nat}
    (hstart : ∃ root keys measurer rest, before = Whole.rules root keys measurer :: rest)
    (he : Explained before r) (hs : r.source = .record rid) (hx : before.find rid = some x)
    (hrefl : x.kind = "reflex") :
    r.writer = "responder" ∧ ∃ k, x.source = .signed k ∧ trusted before k = true ∧
      personMay before k "x" r.kind = true := by
  obtain ⟨root, keys, measurer, rest, rfl⟩ := hstart
  have h1 : Node.find (Whole.rules root keys measurer :: rest) 1 =
      some (Whole.rules root keys measurer) := by simp [Node.find, Whole.rules]
  rcases he with ⟨-, -, h⟩ | ⟨k, h, -⟩ | ⟨ask, asker, agent, hask, -, h, -⟩ |
      ⟨hw, rid', y, k, h, hy, -, hys, hk, hm⟩ | ⟨-, h⟩
  · rw [hs] at h; cases h; rw [h1] at hx; cases hx; simp [Whole.rules] at hrefl
  · rw [hs] at h; cases h
  · -- an agent record's source is an ask, which is not a reflex
    rw [hs] at h; cases h
    simp only [askOf, hx, hrefl] at hask
    simp at hask
  · rw [hs] at h; cases h; rw [hy] at hx; cases hx
    exact ⟨hw, k, hys, hk, hm⟩
  · rw [hs] at h; cases h; rw [h1] at hx; cases hx; simp [Whole.rules] at hrefl

/-- 4. Anything signed was signed by a trusted person, as themself. So an
approved proposal took effect only because a person signed it. -/
theorem signed_by_a_person {before : Node} {r : Record} {k : String}
    (he : Explained before r) (hs : r.source = .signed k) :
    trusted before k = true ∧ r.writer = k := by
  rcases he with ⟨-, -, h⟩ | ⟨k', h, hw, ht, -⟩ | ⟨_, _, _, -, -, h, -⟩ |
      ⟨-, _, _, _, h, -⟩ | ⟨-, h⟩
  · rw [hs] at h; cases h
  · rw [hs] at h; cases h; exact ⟨ht, hw⟩
  · rw [hs] at h; cases h
  · rw [hs] at h; cases h
  · rw [hs] at h; cases h

/-- And a read needs both: if the agent's read left the node as it was,
the asker and the document both allow `r` on that kind. -/
theorem read_needs_both {node : Node} {ask : Nat} {kind asker agent : String}
    (hask : askOf node ask = some (asker, agent))
    (hread : step node (.agent ask (.read kind)) = node) :
    personMay node asker "r" kind = true ∧ documentAllows node agent "r" kind = true := by
  simp only [step, hask] at hread
  split at hread
  · rename_i h; simp only [Bool.and_eq_true] at h; exact h
  · have := congrArg List.length hread
    simp [add] at this

/-! ### A run -/

def steps : List Step :=
  [ .sign "haelan" "permission" [("holder", "haelan"), ("letter", "r"), ("kind", "network.Link")],
    .sign "haelan" "permission" [("holder", "haelan"), ("letter", "x"), ("kind", "network.Reset")],
    .sign "haelan" "agent" [("name", "helper"), ("permission", "r:network.Link"),
                            ("permission", "x:network.Reset"), ("permission", "x:node.Reboot")],
    .offer "network" "network.Reset",
    .offer "node" "node.Reboot",
    .sign "haelan" "ask" [("agent", "helper"), ("question", "why is eth0 down?")],
    .agent 7 (.read "network.Link"),
    .agent 7 (.tool "network.Reset" [("link", "eth0")]),
    .agent 7 (.tool "node.Reboot" []),
    .agent 7 (.write "network.Link" [("mtu", "9000")]),
    .agent 7 (.fire 3),
    .agent 7 (.propose "network.Link" [("name", "eth0"), ("mtu", "1500")]),
    .approve "haelan" 12 ]

def final : Node := steps.foldl step [Whole.rules "ceremony" ["haelan"] "tpm"]

#eval final.map (fun r => (r.id, r.writer, r.kind, r.fields, Refusals.Source.show r.source))

end Cage
