-- SPDX-License-Identifier: MPL-2.0

import Ring

/-! Who judges an act. -/

/-! ## Piece 20: who decides whether an act worked

Generic: any condition, any act, any facts.

- A **fact** is written by a witness (eBPF, a metric): `name`, `value`.
- A **condition** is written only by its owner: `name`, `status`.
- A **hypothesis** names a condition and predicts which facts will read
  `clear` if the act works (`condition`, and one `clears` per fact; at
  least one). Anyone may write one.
- An **act** is written by the actor, and must point at a hypothesis
  already on the node. So the prediction always comes first.
- A **verdict** names an act (`act`) and says `worked` or `failed`. Only
  the judge writes one.

The start (record 1) names each condition's owner, the witnesses, the
actor and the judge. Each name holds one role: a name given two roles is
refused as both, so a witness is never the actor, the judge or an owner.

A witness only observes: it writes facts and nothing else. Only a
witness writes facts. What makes a witness REAL (it sees from somewhere
the actor can't touch, like the kernel below a program) is the
platform's job, rule 5 and the sandbox, and is not proven here. Who wrote a record is the `writer` the one way in recorded; the
signatures behind it are piece 11's work, not repeated here. -/

namespace Judging

open Whole (rulesField)

def field (r : Record) (name : String) : String := (r.fields.lookup name).getD ""
/-- A decimal number written in a field (digits only). -/
def num (s : String) : Nat := s.toList.foldl (fun n c => n * 10 + (c.toNat - '0'.toNat)) 0

def isOwner (node : Node) (cond part : String) : Bool :=
  (rulesField node "owner").contains (cond ++ ":" ++ part)
def isWitness (node : Node) (w : String) : Bool := (rulesField node "witness").contains w
def isActor (node : Node) (a : String) : Bool := (rulesField node "actor").contains a
def isJudge (node : Node) (j : String) : Bool := (rulesField node "judge").contains j
/-- Owns some condition. -/
def ownsAny (node : Node) (w : String) : Bool :=
  (rulesField node "owner").any fun s => s.endsWith (":" ++ w)

/-- Each name holds one role. -/
def onlyWitness (node : Node) (w : String) : Bool :=
  isWitness node w && !isActor node w && !isJudge node w && !ownsAny node w
def onlyActor (node : Node) (w : String) : Bool :=
  isActor node w && !isWitness node w && !isJudge node w && !ownsAny node w
def onlyJudge (node : Node) (w : String) : Bool :=
  isJudge node w && !isWitness node w && !isActor node w && !ownsAny node w
def onlyOwner (node : Node) (cond w : String) : Bool :=
  isOwner node cond w && !isWitness node w && !isActor node w && !isJudge node w
/-- No role at all: the agent, a person. -/
def noRole (node : Node) (w : String) : Bool :=
  !isWitness node w && !isActor node w && !isJudge node w && !ownsAny node w

/-- The condition met, said by its owner, after the act. -/
def conditionMetAfter (node : Node) (a hyp : Record) : Bool :=
  node.any fun c => c.kind == "condition" && field c "name" == field hyp "condition" &&
    field c "status" == "met" && onlyOwner node (field hyp "condition") c.writer && a.id < c.id

/-- The facts a hypothesis predicts will clear. -/
def clears (hyp : Record) : List String :=
  (hyp.fields.filter (·.1 == "clears")).map (·.2)

/-- One predicted fact reads clear, said by a witness, after the act. -/
def clearAfter (node : Node) (a : Record) (name : String) : Bool :=
  node.any fun f => f.kind == "fact" && field f "name" == name &&
    field f "value" == "clear" && onlyWitness node f.writer && a.id < f.id

/-- Every predicted fact reads clear after the act, and there is at
least one. -/
def predictedClearAfter (node : Node) (a hyp : Record) : Bool :=
  !(clears hyp).isEmpty && (clears hyp).all (clearAfter node a)

/-- The hypothesis an act points at. -/
def hypothesisOf (node : Node) (a : Record) : Option Record :=
  match a.source with
  | .record h => node.find h
  | .signed _ => none

/-- A verdict: about an act on the node, never by whoever acted, and
`worked` only if the owner and the witnesses say so after the act. (Who
may write it, the judge, is checked in `check`.) -/
def verdictOk (node : Node) (r : Record) : Bool :=
  match node.find (num (field r "act")) with
  | none => false
  | some a =>
    match hypothesisOf node a with
    | none => false
    | some hyp =>
      a.kind == "act" && a.id < r.id && r.writer != a.writer &&
      (if field r "result" == "worked" then
         conditionMetAfter node a hyp && predictedClearAfter node a hyp
       else field r "result" == "failed")

/-- An act: by the actor, pointing at an earlier hypothesis. -/
def actOk (node : Node) (r : Record) : Bool :=
  match r.source with
  | .record h =>
    h < r.id && (match node.find h with
                 | some hyp => hyp.kind == "hypothesis"
                 | none => false)
  | .signed _ => false

def check (node : Node) (r : Record) : Bool :=
  if r.kind == "rules" || r.kind == "refusal" then false
  else if r.kind == "fact" then onlyWitness node r.writer
  else if r.kind == "condition" then onlyOwner node (field r "name") r.writer
  else if r.kind == "hypothesis" then noRole node r.writer
  else if r.kind == "act" then onlyActor node r.writer && actOk node r
  else if r.kind == "verdict" then onlyJudge node r.writer && verdictOk node r
  else false

def candidate (node : Node) (p : Proposal) : Record :=
  { id := node.length + 1, kind := p.kind, fields := p.fields,
    source := p.source, writer := p.writer }

def refusal (node : Node) (p : Proposal) : Record :=
  { id := node.length + 1, kind := "refusal",
    fields := [("asked-by", p.writer), ("kind", p.kind)],
    source := .record 1, writer := "intake" }

/-- The one way in. -/
def intake (node : Node) (p : Proposal) : Node :=
  if check node (candidate node p) then node ++ [candidate node p]
  else node ++ [refusal node p]

def rules (root : String) (fields : List (String × String)) : Record :=
  { id := 1, kind := "rules", fields := fields, source := .signed root, writer := "ceremony" }

inductive Reachable : Node → Prop where
  | start (root : String) (fields : List (String × String)) : Reachable [rules root fields]
  | step {node : Node} (p : Proposal) : Reachable node → Reachable (intake node p)

/-! ### Every record passed the check on the node as it was then -/

theorem every_record_checked {node : Node} (h : Reachable node) :
    ∀ r ∈ node, r.kind ≠ "rules" → r.kind ≠ "refusal" →
      ∃ before more, node = before ++ [r] ++ more ∧ check before r = true := by
  induction h with
  | start root fields =>
    intro r hr hk _
    simp only [List.mem_singleton] at hr
    subst hr; exact absurd rfl hk
  | @step node p _ ih =>
    intro r hr hk hk2
    by_cases hc : check node (candidate node p) = true
    · have he : intake node p = node ++ [candidate node p] := by simp [intake, hc]
      rw [he] at hr ⊢
      simp only [List.mem_append, List.mem_singleton] at hr
      rcases hr with hr | rfl
      · obtain ⟨b, m, hn, hb⟩ := ih r hr hk hk2
        exact ⟨b, m ++ [candidate node p], by simp [hn], hb⟩
      · exact ⟨node, [], by simp, hc⟩
    · have he : intake node p = node ++ [refusal node p] := by simp [intake, hc]
      rw [he] at hr ⊢
      simp only [List.mem_append, List.mem_singleton] at hr
      rcases hr with hr | rfl
      · obtain ⟨b, m, hn, hb⟩ := ih r hr hk hk2
        exact ⟨b, m ++ [refusal node p], by simp [hn], hb⟩
      · exact absurd rfl hk2

/-! ### The roles -/

/-- Spelled out: a check passed means, for the writer's role, ... -/
theorem checked_role {node : Node} {r : Record} (hc : check node r = true) :
    (isWitness node r.writer = true → r.kind = "fact") ∧
    (isActor node r.writer = true → r.kind = "act") ∧
    (isJudge node r.writer = true → r.kind = "verdict") := by
  refine ⟨fun hw => ?_, fun hw => ?_, fun hw => ?_⟩ <;>
  · unfold check at hc
    by_cases k1 : r.kind = "fact" <;> by_cases k2 : r.kind = "condition" <;>
    by_cases k3 : r.kind = "hypothesis" <;> by_cases k4 : r.kind = "act" <;>
    by_cases k5 : r.kind = "verdict" <;>
    simp_all [onlyWitness, onlyActor, onlyJudge, onlyOwner, noRole]

/-- A witness only observes: everything a witness ever wrote is a fact. -/
theorem witness_only_observes {node : Node} (h : Reachable node) :
    ∀ r ∈ node, r.kind ≠ "rules" → r.kind ≠ "refusal" →
      ∃ before more, node = before ++ [r] ++ more ∧
        (isWitness before r.writer = true → r.kind = "fact") ∧
        (isActor before r.writer = true → r.kind = "act") ∧
        (isJudge before r.writer = true → r.kind = "verdict") := by
  intro r hr hk hk2
  obtain ⟨before, more, hn, hc⟩ := every_record_checked h r hr hk hk2
  exact ⟨before, more, hn, checked_role hc⟩

/-- Only a witness writes facts, and that witness holds no other role. -/
theorem only_witnesses_write_facts {node : Node} (h : Reachable node) :
    ∀ r ∈ node, r.kind = "fact" →
      ∃ before more, node = before ++ [r] ++ more ∧ onlyWitness before r.writer = true := by
  intro r hr hk
  obtain ⟨before, more, hn, hc⟩ :=
    every_record_checked h r hr (by rw [hk]; decide) (by rw [hk]; decide)
  refine ⟨before, more, hn, ?_⟩
  simpa [check, hk] using hc

/-! ### The verdict theorems -/

/-- Every verdict, on any node the intake can build, came from the judge
(who holds no other role), is about an act on the node, never from
whoever acted, and the act's hypothesis is on the node. -/
theorem verdict_by_judge {node : Node} (h : Reachable node) :
    ∀ r ∈ node, r.kind = "verdict" →
      ∃ before a hyp, (∃ more, node = before ++ [r] ++ more) ∧
        onlyJudge before r.writer = true ∧
        before.find (num (field r "act")) = some a ∧ a.kind = "act" ∧
        hypothesisOf before a = some hyp ∧
        r.writer ≠ a.writer := by
  intro r hr hk
  obtain ⟨before, more, hn, hc⟩ :=
    every_record_checked h r hr (by rw [hk]; decide) (by rw [hk]; decide)
  have hb : onlyJudge before r.writer = true ∧ verdictOk before r = true := by
    simpa [check, hk] using hc
  obtain ⟨hj, hv⟩ := hb
  unfold verdictOk at hv
  split at hv
  · exact absurd hv (by decide)
  · rename_i a ha
    split at hv
    · exact absurd hv (by decide)
    · rename_i hyp hh
      simp only [Bool.and_eq_true, bne_iff_ne, ne_eq, beq_iff_eq,
        decide_eq_true_eq] at hv
      obtain ⟨⟨⟨hak, _⟩, hw⟩, _⟩ := hv
      exact ⟨before, a, hyp, ⟨more, hn⟩, hj, ha, hak, hh, hw⟩

/-- A verdict of `worked` means the measurements said so after the act:
the condition's owner says it is met, and a witness reported every
predicted fact clear (`every_prediction_measured` spells that out). -/
theorem worked_means_measured {node : Node} (h : Reachable node) :
    ∀ r ∈ node, r.kind = "verdict" → field r "result" = "worked" →
      ∃ before a hyp, (∃ more, node = before ++ [r] ++ more) ∧
        before.find (num (field r "act")) = some a ∧
        hypothesisOf before a = some hyp ∧
        conditionMetAfter before a hyp = true ∧
        predictedClearAfter before a hyp = true := by
  intro r hr hk hres
  obtain ⟨before, more, hn, hc⟩ :=
    every_record_checked h r hr (by rw [hk]; decide) (by rw [hk]; decide)
  have hb : onlyJudge before r.writer = true ∧ verdictOk before r = true := by
    simpa [check, hk] using hc
  have hv := hb.2
  unfold verdictOk at hv
  split at hv
  · exact absurd hv (by decide)
  · rename_i a ha
    split at hv
    · exact absurd hv (by decide)
    · rename_i hyp hh
      simp only [hres, Bool.and_eq_true, ite_true, beq_self_eq_true] at hv
      exact ⟨before, a, hyp, ⟨more, hn⟩, ha, hh, hv.2.1, hv.2.2⟩

/-- Spelled out: "worked" needs at least one predicted fact, and a
witness (holding no other role) reported each one clear after the act. -/
theorem every_prediction_measured {node : Node} {a hyp : Record}
    (h : predictedClearAfter node a hyp = true) :
    clears hyp ≠ [] ∧
    ∀ name ∈ clears hyp, ∃ f ∈ node, f.kind = "fact" ∧ field f "name" = name ∧
      field f "value" = "clear" ∧ onlyWitness node f.writer = true ∧ a.id < f.id := by
  simp only [predictedClearAfter, Bool.and_eq_true, Bool.not_eq_true',
    List.isEmpty_eq_false_iff, List.all_eq_true] at h
  refine ⟨h.1, fun name hn => ?_⟩
  have := h.2 name hn
  simp only [clearAfter, List.any_eq_true, Bool.and_eq_true, beq_iff_eq,
    decide_eq_true_eq] at this
  obtain ⟨f, hf, ⟨⟨⟨⟨k, n⟩, v⟩, w⟩, lt⟩⟩ := this
  exact ⟨f, hf, k, n, v, w, lt⟩

/-- Every act was written by the actor (holding no other role) and points
at a hypothesis that came before it. -/
theorem prediction_first {node : Node} (h : Reachable node) :
    ∀ r ∈ node, r.kind = "act" →
      ∃ hid hyp, r.source = .record hid ∧ hid < r.id ∧ hyp.kind = "hypothesis" ∧
        ∃ before more, node = before ++ [r] ++ more ∧ before.find hid = some hyp ∧
          onlyActor before r.writer = true := by
  intro r hr hk
  obtain ⟨before, more, hn, hc⟩ :=
    every_record_checked h r hr (by rw [hk]; decide) (by rw [hk]; decide)
  have hb : onlyActor before r.writer = true ∧ actOk before r = true := by
    simpa [check, hk] using hc
  obtain ⟨hact, ha⟩ := hb
  unfold actOk at ha
  split at ha
  · rename_i hid hs
    simp only [Bool.and_eq_true, decide_eq_true_eq] at ha
    obtain ⟨hlt, hf⟩ := ha
    split at hf
    · rename_i hyp hfind
      exact ⟨hid, hyp, hs, hlt, by simpa using hf, before, more, hn, hfind, hact⟩
    · exact absurd hf (by decide)
  · exact absurd ha (by decide)

/-! ### Example run

The link `eth0` is down. Two witnesses report trouble. The first sees
carrier loss and the second sees packet drops. The agent predicts that
resetting the link will resolve both. The responder resets the link.
The system refuses the responder's attempt to judge its own work and
a witness's attempt to intervene. The judge must wait for both witnesses
to confirm recovery. Even then, the owner cannot issue the verdict. -/

def start : Node :=
  [rules "ceremony" [("owner", "eth0.up:network"), ("witness", "ebpf"),
                     ("witness", "metrics"), ("actor", "responder"), ("judge", "judge")]]

def asks : List Proposal :=
  [ { kind := "fact", fields := [("name", "eth0.carrier"), ("value", "lost")],
      source := .record 1, writer := "ebpf" },                                   -- 2
    { kind := "fact", fields := [("name", "eth0.drops"), ("value", "rising")],
      source := .record 1, writer := "metrics" },                                -- 3
    { kind := "condition", fields := [("name", "eth0.up"), ("status", "unmet")],
      source := .record 2, writer := "network" },                                -- 4
    { kind := "hypothesis",
      fields := [("condition", "eth0.up"), ("clears", "eth0.carrier"), ("clears", "eth0.drops")],
      source := .record 2, writer := "agent" },                                  -- 5
    { kind := "act", fields := [("do", "network.Reset"), ("link", "eth0")],
      source := .record 5, writer := "responder" },                              -- 6
    { kind := "verdict", fields := [("act", "6"), ("result", "worked")],
      source := .record 6, writer := "responder" },                              -- 7 refused: it acted
    { kind := "act", fields := [("do", "network.Reset"), ("link", "eth0")],
      source := .record 5, writer := "metrics" },                                -- 8 refused: a witness
    { kind := "fact", fields := [("name", "eth0.carrier"), ("value", "clear")],
      source := .record 1, writer := "ebpf" },                                   -- 9
    { kind := "condition", fields := [("name", "eth0.up"), ("status", "met")],
      source := .record 9, writer := "network" },                                -- 10
    { kind := "verdict", fields := [("act", "6"), ("result", "worked")],
      source := .record 6, writer := "judge" },                                  -- 11 refused: drops not clear
    { kind := "fact", fields := [("name", "eth0.drops"), ("value", "clear")],
      source := .record 1, writer := "metrics" },                                -- 12
    { kind := "verdict", fields := [("act", "6"), ("result", "worked")],
      source := .record 6, writer := "network" },                                -- 13 refused: not the judge
    { kind := "verdict", fields := [("act", "6"), ("result", "worked")],
      source := .record 6, writer := "judge" } ]                                 -- 14

def final : Node := asks.foldl intake start

#eval final.map (fun r => (r.id, r.writer, r.kind, r.fields))

theorem the_run :
    (final.map (·.kind)) =
      ["rules", "fact", "fact", "condition", "hypothesis", "act", "refusal", "refusal",
       "fact", "condition", "refusal", "fact", "refusal", "verdict"] := by
  decide +kernel

/-- A start that gives one name two roles: `ebpf` is both a witness and
the actor. It is refused as both: its facts and its acts never get in. -/
theorem two_roles_refused :
    let n : Node := [rules "ceremony" [("witness", "ebpf"), ("actor", "ebpf")]]
    (intake n { kind := "fact", fields := [("name", "x"), ("value", "clear")],
                source := .record 1, writer := "ebpf" }).getLast?.map (·.kind) = some "refusal" ∧
    (intake n { kind := "act", fields := [], source := .record 1,
                writer := "ebpf" }).getLast?.map (·.kind) = some "refusal" := by
  decide +kernel

end Judging
