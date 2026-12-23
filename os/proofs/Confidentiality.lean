-- SPDX-License-Identifier: MPL-2.0

import Views
import Replacement

/- Confidentiality of modeled observations. This is a host-side mathematical
   study. Access is supplied by a trusted policy at the observation point.
   Keys are stable public names when released. Values are atomic. -/
namespace Confidentiality

/-- All components of a selected address matter. -/
structure Key where
  subject : String
  kind : String
  version : Nat
  facet : String
  id : String
  deriving DecidableEq, Repr

inductive Fact where
  | entry (k : Key)
  | field (k : Key) (name value : String)
  | note (k : Key) (topic text : String)
  | link (src : Key) (label : String) (dst : Key)
  deriving DecidableEq, Repr

abbrev World := List Fact

def owner : Fact → Key
  | .entry k | .field k .. | .note k .. | .link k .. => k

/-- These predicates describe separate disclosure decisions. In particular,
    a visible row does not make its field names or relationships public. -/
structure Access where
  entry : Key → Bool
  field : Key → String → Bool
  note : Key → String → Bool
  link : Key → String → Key → Bool

def permits (a : Access) : Fact → Bool
  | .entry k => a.entry k
  | .field k name _ => a.entry k && a.field k name
  | .note k topic _ => a.entry k && a.note k topic
  | .link src name dst => a.entry src && a.entry dst && a.link src name dst

def restrict (a b : Access) : Access where
  entry k := a.entry k && b.entry k
  field k f := a.field k f && b.field k f
  note k s := a.note k s && b.note k s
  link k l t := a.link k l t && b.link k l t

def project (a : Access) (w : World) := w.filter (permits a)
def Same (a : Access) (x y : World) : Prop := project a x = project a y

variable {a b : Access} {x y : World} {f : Fact}

theorem permitted (a : Access) (w : World) (f : Fact) :
    f ∈ project a w ↔ f ∈ w ∧ permits a f = true := List.mem_filter

theorem hidden_insert (a : Access) (before after : World) (denied : permits a f = false) :
    Same a (before ++ f :: after) (before ++ after) := by
  simp [Same, project, denied]

theorem shared (a b : Access) (f : Fact) :
    permits (restrict a b) f = (permits a f && permits b f) := by
  cases f <;> simp [permits, restrict, Bool.and_assoc, Bool.and_left_comm]

theorem both_filters (a b : Access) (w : World) :
    project (restrict a b) w = project b (project a w) := by
  induction w with
  | nil => rfl
  | cons head tail ih =>
    unfold project at ih ⊢
    cases ha : permits a head <;> cases hb : permits b head <;>
      simp [shared, ha, hb, ih]

theorem narrower (same : Same a x y) (b : Access) : Same (restrict a b) x y := by
  unfold Same at *
  rw [both_filters, both_filters, same]

/-- A test for any new observation, even a future interface that reads
    the raw world. Quantification includes insertions at every position. -/
def Private {α : Type} (a : Access) (see : World → α) : Prop :=
  ∀ x y, Same a x y → see x = see y

def IgnoresOne {α : Type} (a : Access) (see : World → α) : Prop :=
  ∀ before after f, permits a f = false → see (before ++ f :: after) = see (before ++ after)

theorem erase_hidden {α : Type} {see : World → α} (one : IgnoresOne a see)
    (before after : World) : see (before ++ after) = see (before ++ project a after) := by
  induction after generalizing before with
  | nil => rfl
  | cons head tail ih =>
    cases ha : permits a head with
    | false =>
      rw [one before tail head ha, ih]
      simp [project, ha]
    | true =>
      have step := ih (before ++ [head])
      simpa [project, ha] using step

theorem private_iff_one {α : Type} (a : Access) (see : World → α) :
    Private a see ↔ IgnoresOne a see := by
  constructor
  · intro safe before after f denied
    exact safe _ _ (hidden_insert a before after denied)
  · intro one l r same
    have reduce (w : World) : see w = see (project a w) := erase_hidden one [] w
    exact (reduce l).trans ((congrArg see same).trans (reduce r).symm)

theorem private_iff_projection {α : Type} (a : Access) (see : World → α) :
    Private a see ↔ ∀ w, see w = see (project a w) := by
  constructor
  · intro safe w
    exact erase_hidden ((private_iff_one _ _).mp safe) [] w
  · intro reduce l r same
    exact (reduce l).trans ((congrArg see same).trans (reduce r).symm)

/-- Remove dangling data even if the caller would be entitled to the
    missing endpoint. A visible edge needs two visible, present entries. -/
def attached (rows : World) (f : Fact) : Bool :=
  rows.contains (.entry (owner f)) &&
  match f with
  | .link _ _ dst => rows.contains (.entry dst)
  | _ => true

def catalog (a : Access) (w : World) : World :=
  let rows := project a w
  rows.filter (attached rows)

theorem exposed_iff (a : Access) (w : World) (f : Fact) :
    f ∈ catalog a w ↔ f ∈ w ∧ permits a f = true ∧ attached (project a w) f = true := by
  simp only [catalog, List.mem_filter, permitted, and_assoc]

theorem visible_entry (a : Access) (w : World) (k : Key) :
    .entry k ∈ catalog a w ↔ .entry k ∈ w ∧ a.entry k = true := by
  rw [exposed_iff]
  simp [attached, owner, permits, permitted]
  exact fun mem ok => ⟨mem, ok⟩

theorem visible_edge (a : Access) (w : World) (s t : Key) (label : String) :
    .link s label t ∈ catalog a w ↔
    .link s label t ∈ w ∧ a.link s label t = true ∧
    .entry s ∈ catalog a w ∧ .entry t ∈ catalog a w := by
  rw [exposed_iff, visible_entry, visible_entry]
  simp [attached, owner, permits, permitted]
  grind

theorem visible_field (a : Access) (w : World) (k : Key) (name value : String) :
    .field k name value ∈ catalog a w ↔
    .field k name value ∈ w ∧ a.field k name = true ∧ .entry k ∈ catalog a w := by
  rw [exposed_iff, visible_entry]
  simp [attached, owner, permits, permitted]
  grind

theorem visible_document (a : Access) (w : World) (k : Key) (topic text : String) :
    .note k topic text ∈ catalog a w ↔
    .note k topic text ∈ w ∧ a.note k topic = true ∧ .entry k ∈ catalog a w := by
  rw [exposed_iff, visible_entry]
  simp [attached, owner, permits, permitted]
  grind

theorem same_catalog (same : Same a x y) : catalog a x = catalog a y := by
  unfold Same at same
  simp only [catalog, same]

/-- Minimize before a caller delegates a question. The assistant's larger personal
    grant cannot expand the source in this model. -/
theorem shared_disclosure (a b : Access) (w : World) (f : Fact)
    (seen : f ∈ catalog (restrict a b) w) :
    f ∈ catalog a w ∧ f ∈ catalog b w := by
  cases f with
  | entry k =>
    simp only [visible_entry, restrict, Bool.and_eq_true] at *
    grind
  | field k n v =>
    simp only [visible_field, visible_entry, restrict, Bool.and_eq_true] at *
    grind
  | note k n v =>
    simp only [visible_document, visible_entry, restrict, Bool.and_eq_true] at *
    grind
  | link s l t =>
    simp only [visible_edge, visible_entry, restrict, Bool.and_eq_true] at *
    grind

inductive Axis where
  | subject | facet
  deriving DecidableEq, Repr

def group : Axis → Key → String
  | .subject, k => k.subject
  | .facet, k => k.facet

def keys (rows : World) : List Key :=
  (rows.filterMap fun f => match f with
   | .entry k => some k
   | _ => none).eraseDups

def members (rows : World) (axis : Axis) (heading : String) : List Key :=
  (keys rows).filter fun k => group axis k == heading

theorem keys_exact (rows : World) (k : Key) : k ∈ keys rows ↔ .entry k ∈ rows := by
  simp only [keys, List.mem_eraseDups, List.mem_filterMap]
  constructor
  · rintro ⟨f, present, eq⟩
    cases f <;> simp at eq
    subst k
    exact present
  · intro present
    exact ⟨.entry k, present, rfl⟩

theorem route_exact (a : Access) (w : World) (axis : Axis) (k : Key) (heading : String) :
    k ∈ members (catalog a w) axis heading ↔
    (.entry k ∈ w ∧ a.entry k = true) ∧ group axis k = heading := by
  simp [members, keys_exact, visible_entry]

def select (rows : World) (axis : Axis) (heading : String) (k : Key) : Option Key :=
  if (members rows axis heading).contains k then some k else none

theorem same_target (a : Access) (w : World) (k : Key) (axis : Axis) :
    select (catalog a w) axis (group axis k) k =
      if .entry k ∈ w ∧ a.entry k = true then some k else none := by
  simp [select, route_exact]

/-- A destination is a full key. Choosing it supplies no grant. The
    authoritative decision is a separate input, not a public answer. -/
theorem both_orders {Question Answer : Type} (a : Access) (w : World) (k : Key)
    (present : .entry k ∈ w) (allowed : a.entry k = true)
    (judge : Question → Key → Answer) (q : Question) :
    (select (catalog a w) .subject k.subject k).map (judge q) = some (judge q k) ∧
    (select (catalog a w) .facet k.facet k).map (judge q) = some (judge q k) := by
  have both (axis : Axis) :
      (select (catalog a w) axis (group axis k) k).map (judge q) = some (judge q k) := by
    rw [same_target, ite_eq_left ⟨present, allowed⟩]
    rfl
  exact ⟨both .subject, both .facet⟩

inductive Query where
  | headings (axis : Axis)
  | count (axis : Axis) (heading : String)
  | page (axis : Axis) (heading : String) (offset size : Nat)
  | visit (axis : Axis) (heading : String) (k : Key)
  | details (k : Key)
  | manual (k : Key)
  | relations (k : Key)
  | context
  deriving DecidableEq, Repr

inductive Reply where
  | headings (names : List String)
  | count (n : Nat)
  | page (entries : List Key) (more : Bool)
  | destination (k : Key)
  | facts (rows : World)
  | unavailable
  deriving DecidableEq, Repr

def details (rows : World) (k : Key) (keep : Fact → Bool) : Reply :=
  if rows.contains (.entry k) then
    .facts (rows.filter fun f => owner f == k && keep f)
  else .unavailable

/-- Pagination, deduplication, joins and rendering happen on the
    authorized input. An absent record and a withheld record give
    the same outward answer. The protected audit can still distinguish them. -/
def render (rows : World) : Query → Reply
  | .headings axis => .headings ((keys rows).map (group axis)).eraseDups
  | .count axis name => .count (members rows axis name).length
  | .page axis name offset size =>
    let tail := (members rows axis name).drop offset
    .page (tail.take size) (size < tail.length)
  | .visit axis name k =>
    match select rows axis name k with
    | none => .unavailable
    | some found => .destination found
  | .details k => details rows k fun f => match f with | .field .. => true | _ => false
  | .manual k => details rows k fun f => match f with | .note .. => true | _ => false
  | .relations k => details rows k fun f => match f with | .link .. => true | _ => false
  | .context => .facts rows

def respond (a : Access) (w : World) (q : Query) := render (catalog a w) q

theorem all_answers (same : Same a x y) (q : Query) :
    respond a x q = respond a y q := by
  rw [respond, respond, same_catalog same]

theorem all_hidden_edits (a : Access) (q : Query) :
    IgnoresOne a (fun w => respond a w q) :=
  (private_iff_one _ _).mp (fun _ _ same => all_answers same q)

theorem missing_or_withheld {k : Key} (absent : .entry k ∉ x ∨ a.entry k = false)
    (axis : Axis) (heading : String) :
    respond a x (.visit axis heading k) = .unavailable ∧
    respond a x (.details k) = .unavailable ∧
    respond a x (.manual k) = .unavailable ∧
    respond a x (.relations k) = .unavailable := by
  have none : ¬ (.entry k ∈ x ∧ a.entry k = true) := by grind
  simp [respond, render, details, select, route_exact, visible_entry, none]

theorem visible_path {k : Key} (present : .entry k ∈ x) (allowed : a.entry k = true)
    (axis : Axis) :
    respond a x (.visit axis (group axis k) k) = .destination k := by
  simp [respond, render, same_target, present, allowed]

/-- Grant no public ranking, clock or redaction count beyond the facts.
    A future deterministic rendering has the same property. -/
theorem derived {α : Type} (format : World → α) (a : Access) :
    Private a (fun w => format (catalog a w)) :=
  fun _ _ same => congrArg format (same_catalog same)

theorem exact_for_queries (a : Access) (x y : World) :
    (∀ q, respond a x q = respond a y q) ↔ catalog a x = catalog a y := by
  constructor
  · intro agree
    exact Reply.facts.inj (agree .context)
  · intro eq q
    simp only [respond, eq]

/-- Read-only sessions. A turn is an opportunity to ask a question.
    Its availability is public. We do not turn hidden writes into extra
    turns. Both grants are checked afresh, even on a repeated query. -/
structure Frame where
  caller : Access
  assistant : Access
  data : World

abbrev Transcript := List (Query × Reply)
abbrev Strategy := Transcript → Option Query

def ask (frame : Frame) (q : Query) : Reply :=
  respond (restrict frame.caller frame.assistant) frame.data q

def interact (plan : Strategy) (prior : Transcript) : List Frame → Transcript
  | [] => prior
  | step :: later =>
    match plan prior with
    | none => prior
    | some q => interact plan (prior ++ [(q, ask step q)]) later

inductive Aligned : List Frame → List Frame → Prop where
  | start : Aligned [] []
  | next {later more : List Frame} (caller assistant : Access) (x y : World)
      (opaquePart : Same (restrict caller assistant) x y)
      (rest : Aligned later more) :
      Aligned (⟨caller,assistant,x⟩ :: later) (⟨caller,assistant,y⟩ :: more)

/-- Prior questions, early stopping, and each subsequent choice are
    preserved. Both policies may change from one turn to the next. -/
theorem adaptive {ls rs : List Frame} (aligned : Aligned ls rs) (plan : Strategy)
    (prior : Transcript) : interact plan prior ls = interact plan prior rs := by
  induction aligned generalizing prior with
  | start => rfl
  | next caller agent l r same _ ih =>
    rw [interact, interact]
    cases chosen : plan prior with
    | none => rfl
    | some q =>
      have eq : ask ⟨caller,agent,l⟩ q = ask ⟨caller,agent,r⟩ q := all_answers same q
      simp only [eq]
      exact ih _

theorem summary {ls rs : List Frame} (aligned : Aligned ls rs) (plan : Strategy)
    (prior : Transcript) {α : Type} (report : Transcript → α) :
    report (interact plan prior ls) = report (interact plan prior rs) :=
  congrArg report (adaptive aligned plan prior)

theorem delegated (same : Same a x y) (agent : Access) (q : Query) :
    ask ⟨a,agent,x⟩ q = ask ⟨a,agent,y⟩ q := all_answers (narrower same agent) q

/-- An agent can also restrict the caller. -/
theorem restricted_by_agent (same : Same b x y) (caller : Access) (q : Query) :
    ask ⟨caller,b,x⟩ q = ask ⟨caller,b,y⟩ q := by
  apply all_answers
  unfold Same at *
  have swap (w : World) : project (restrict caller b) w = project (restrict b caller) w := by
    unfold project
    have eq : permits (restrict caller b) = permits (restrict b caller) := by
      funext f
      rw [shared, shared, Bool.and_comm]
    rw [eq]
  rw [swap, swap, both_filters, both_filters, same]

/-- One visible update when the released catalog changes. The empty
    list means silence. The channel does not send an empty packet. -/
def change (a : Access) (before after : World) : List World :=
  if catalog a before = catalog a after then [] else [catalog a after]

def follow (a : Access) (w : World) : List Fact → List World
  | [] => []
  | head :: tail =>
    change a w (w ++ [head]) ++ follow a (w ++ [head]) tail

theorem no_event (a : Access) (w : World) (denied : permits a f = false) :
    change a w (w ++ [f]) = [] := by
  have same : Same a (w ++ [f]) w := by simpa using hidden_insert a w [] denied
  simp [change, same_catalog same]

/-- Appended facts can include links and fields that become usable when
    a later entry arrives. Drop invisible input events entirely. -/
theorem follow_projection (a : Access) (w events : World) :
    follow a w events = follow a (project a w) (project a events) := by
  induction events generalizing w with
  | nil => rfl
  | cons head tail ih =>
    rw [follow, ih]
    cases h : permits a head with
    | false =>
      rw [no_event a w h]
      simp [project, h]
    | true =>
      have c : change a w (w ++ [head]) =
          change a (project a w) (project a w ++ [head]) := by
        have self : Same a w (project a w) := by
          simp [Same, project, List.filter_filter]
        have extra : Same a (w ++ [head]) (project a w ++ [head]) := by
          unfold Same at self ⊢
          simp only [project, List.filter_append] at self ⊢
          rw [← self]
        unfold change
        rw [same_catalog self, same_catalog extra]
      rw [c]
      have hx : project a (head :: tail) = head :: project a tail := by simp [project, h]
      rw [hx, follow]
      simp [project, h]

theorem stream {initial other : World} (old : Same a initial other) (updates : Same a x y) :
    follow a initial x = follow a other y := by
  unfold Same at old updates
  rw [follow_projection a initial, follow_projection a other, old, updates]

namespace Desk

def device : Key := ⟨"network","Link",1,"state","eth0"⟩
def check : Key := ⟨"network","Resolve",1,"check","q"⟩
def response : Key := ⟨"network","Resolve",1,"result","q"⟩
def caseFile : Key := ⟨"archive","Investigation",1,"state","case"⟩

def all : Access :=
  ⟨fun _ => true, fun _ _ => true, fun _ _ => true, fun _ _ _ => true⟩

def guest : Access :=
  { all with
    entry := fun k => k.subject == "network"
    field := fun _ name => name == "carrier"
    note := fun _ topic => topic == "help"
    link := fun _ label _ => label == "answers" }

def ordinary : World :=
  [.entry device, .field device "carrier" "up", .note device "help" "Carrier state",
   .entry check, .entry response, .link response "answers" check]

def additional : World :=
  [.entry caseFile, .field caseFile "finding" "private",
   .note device "diagnosis" "See the private case",
   .field device "reason" "private", .link device "answers" caseFile,
   .link device "internal" response, .link caseFile "answers" check]

def extended := additional ++ ordinary

theorem indistinguishable : Same guest extended ordinary := by
  unfold Same
  decide +kernel

theorem all_questions (q : Query) : respond guest extended q = respond guest ordinary q :=
  all_answers indistinguishable q

theorem useful :
    respond guest extended (.headings .subject) = .headings ["network"] ∧
    respond guest extended (.count .facet "state") = .count 1 ∧
    respond guest extended (.page .facet "state" 0 1) = .page [device] false ∧
    respond guest extended (.details device) = .facts [.field device "carrier" "up"] ∧
    respond guest extended (.manual device) = .facts [.note device "help" "Carrier state"] ∧
    respond guest extended (.relations response) = .facts [.link response "answers" check] ∧
    respond guest extended (.relations device) = .facts [] ∧
    respond guest extended (.visit .facet "result" response) = .destination response ∧
    respond guest extended (.visit .subject "network" response) = .destination response ∧
    respond guest extended (.details caseFile) = .unavailable ∧
    respond all extended (.count .facet "state") = .count 2 := by
  decide +kernel

/- Each contrast evaluates the same pair of synthetic worlds. -/

def firstPage (a : Access) (w : World) :=
  ((members w .facet "state").take 1).filter a.entry

def nextPageFlag (w : World) : Bool := 1 < (members w .facet "state").length

def existenceError (k : Key) (w : World) := if w.contains (.entry k) then "denied" else "missing"

def placeholders (w : World) : List (Option Fact) :=
  w.map fun f => if permits guest f then some f else none

theorem before_filtering :
    render ordinary (.count .facet "state") ≠ render extended (.count .facet "state") ∧
    render ordinary (.headings .subject) ≠ render extended (.headings .subject) ∧
    firstPage guest ordinary = [device] ∧ firstPage guest extended = [] ∧
    nextPageFlag ordinary = false ∧ nextPageFlag extended = true ∧
    existenceError caseFile ordinary ≠ existenceError caseFile extended ∧
    placeholders ordinary ≠ placeholders extended := by
  decide +kernel

/-- Both worlds have exactly the same visible entry keys. Filtering only
    the parent still leaks information about a hidden child. -/
def rowsOnly (a : Access) (w : World) := w.filter fun f => a.entry (owner f)

theorem parent_alone :
    keys (rowsOnly guest extended) = keys (rowsOnly guest ordinary) ∧
    render (rowsOnly guest extended) (.relations device) ≠
      render (rowsOnly guest ordinary) (.relations device) ∧
    render (rowsOnly guest extended) (.manual device) ≠
      render (rowsOnly guest ordinary) (.manual device) ∧
    render (rowsOnly guest extended) (.details device) ≠
      render (rowsOnly guest ordinary) (.details device) := by
  decide +kernel

theorem broader_agent :
    respond all extended .context ≠ respond all ordinary .context ∧
    ask ⟨guest,all,extended⟩ .context = ask ⟨guest,all,ordinary⟩ .context ∧
    ask ⟨all,guest,extended⟩ .context = ask ⟨all,guest,ordinary⟩ .context :=
  ⟨by decide +kernel, delegated indistinguishable _ _, restricted_by_agent indistinguishable _ _⟩

def repeatQuery : Strategy := fun _ => some (.count .facet "state")

theorem revocation_has_a_boundary :
    let narrow : Frame := ⟨guest,all,extended⟩
    let wide : Frame := ⟨all,all,extended⟩
    interact repeatQuery [] [wide,narrow] =
      [(.count .facet "state",.count 2), (.count .facet "state",.count 1)] ∧
    interact repeatQuery [] [wide,narrow] ≠ interact repeatQuery [] [narrow,narrow] := by
  decide +kernel

theorem no_placeholder_events :
    (project guest additional).isEmpty = true ∧
    follow guest ordinary additional = [] ∧
    (additional.map (fun _ => ())).length ≠ 0 := by
  decide +kernel

end Desk

/-- These two conditions are incompatible whenever a required answer
    differs across indistinguishable inputs. This applies to the value
    itself and to any encoding from which it can be recovered. -/
def Confidential {State Output : Type} (release : State → World) (a : Access)
    (showToCaller : State → Output) : Prop :=
  ∀ l r, Same a (release l) (release r) → showToCaller l = showToCaller r

theorem conflict {State Output Value : Type} {release : State → World}
    {l r : State} (same : Same a (release l) (release r)) (must : State → Value)
    (different : must l ≠ must r) (send : State → Output) (recover : Output → Value)
    (exactly : ∀ w, recover (send w) = must w) :
    ¬ Confidential release a send := by
  intro safe
  exact different ((exactly l).symm.trans ((congrArg recover (safe l r same)).trans (exactly r)))

/-- If a public answer has been explicitly authorized as an additional
    disclosure, compare only states that agree on it. It remains possible
    to hide every other difference. This theorem does not grant consent. -/
theorem limited_release {State Value Output : Type} (release : State → World)
    (allowed : State → Value) (format : World → Value → Output)
    {l r : State} (same : Same a (release l) (release r)) (agreed : allowed l = allowed r) :
    format (catalog a (release l)) (allowed l) = format (catalog a (release r)) (allowed r) := by
  rw [same_catalog same, agreed]

namespace Ledger
open Composition
open Composition.Reset (ready setup first second paid lib)
open Succession.Example (start)

/-- Deliberately simple projection of the earlier mathematical node.
    Keep only the records written by a chosen writer. The experiment
    exposes sequence numbers to test the consequences of doing so.
    No OS identifier format or permission policy is assumed. -/
def label (r : Record) : Key := ⟨r.writer, r.kind, 1, "record", toString r.id⟩
def listing (n : Node) : World := n.map fun r => .entry (label r)
def caller : Access := { Desk.all with entry := fun k => k.subject == "two" }

def decisionBit (n : Node) : Bool := (receipt lib n second).accepted
def nextID (n : Node) : Nat := (receipt lib n second).result.id
def refused := SelfMaking.intake lib ready (Composition.Reset.attempt "one" "wrong" ["team"])

theorem reachable :
    SelfMaking.Reachable lib ready ∧ SelfMaking.Reachable lib paid ∧
    SelfMaking.Reachable lib refused := by
  have root : SelfMaking.Reachable lib start := .start _ _ _ _
  have reached : SelfMaking.Reachable lib ready := (run_reachable root setup).1
  exact ⟨reached,.step first reached,.step _ reached⟩

set_option maxRecDepth 10000
set_option maxHeartbeats 4000000

theorem private_spending :
    Same caller (listing ready) (listing paid) ∧
    catalog caller (listing ready) ≠ [] ∧
    (receipt lib ready first).accepted = true ∧
    decisionBit ready = true ∧ decisionBit paid = false := by
  unfold Same
  decide +kernel

theorem no_exact_private_outcome {Output : Type} (send : Node → Output) (recover : Output → Bool)
    (exactly : ∀ n, recover (send n) = decisionBit n) :
    ¬ Confidential listing caller send := by
  obtain ⟨same,_,_,yes,no⟩ := private_spending
  exact conflict same decisionBit (by rw [yes,no]; decide) send recover exactly

theorem private_refusal :
    Same caller (listing ready) (listing refused) ∧
    (receipt lib ready (Composition.Reset.attempt "one" "wrong" ["team"])).accepted = false ∧
    decisionBit ready = true ∧ decisionBit refused = true ∧
    nextID refused = nextID ready + 1 := by
  unfold Same
  decide +kernel

theorem no_exact_private_index {Output : Type} (send : Node → Output) (recover : Output → Nat)
    (exactly : ∀ n, recover (send n) = nextID n) :
    ¬ Confidential listing caller send := by
  obtain ⟨same,_,_,_,succ⟩ := private_refusal
  exact conflict same nextID (by omega) send recover exactly

/-- Public observations derived from logical records survive certified
    replacements, even when private storage order changes. Security
    across different input histories still needs the projection test. -/
theorem across_readers {books : Books} {keep : Floor} (one two : Replacement.Registry books keep)
    {base : Node} (startOK : SelfMaking.Reachable (gate books keep) base)
    (inputs : List Proposal) (extract : Replacement.History → World) (a : Access) (q : Query) :
    respond a (extract (Replacement.readBack one (Replacement.live one base inputs))) q =
    respond a (extract (Replacement.readBack two (Replacement.live two base inputs))) q := by
  rw [Replacement.unchanged_history one startOK, Replacement.unchanged_history two startOK]


/-- The limit already holds on reachable inputs alone. No decision
    function of the authorized listing can reconstruct all true outcomes. -/
abbrev Valid := { n : Node // SelfMaking.Reachable Composition.Reset.lib n }

def permittedInput (n : Valid) := project caller (listing n.val)

theorem reading_cannot_decide :
    ¬ Views.Sufficient permittedInput (fun (_ : Unit) (n : Valid) => decisionBit n.val = true) := by
  intro enough
  let l : Valid := ⟨Composition.Reset.ready, reachable.1⟩
  let r : Valid := ⟨Composition.Reset.paid, reachable.2.1⟩
  obtain ⟨eq,_,_,yes,no⟩ := private_spending
  unfold Same at eq
  have same : permittedInput l = permittedInput r := by simpa only [permittedInput, l, r] using eq
  have agrees := (Views.sufficient_iff _ _).mp enough l r same ()
  have wrong : decisionBit Composition.Reset.paid = true := agrees.mp yes
  rw [no] at wrong
  contradiction

/-- A common correlation key is supplied independently of private
    ordering. This models disclosure of one previously authorized
    decision. It makes no claim that disclosure is permitted in Ouro. -/
def reply (token : Key) (n : Node) := (token, decisionBit n)

theorem exactly_one_decision (token : Key) (l r : Node) :
    reply token l = reply token r ↔ decisionBit l = decisionBit r := by
  simp [reply]

/-- Every other truthful encoding distinguishes at least the pairs
    separated by the decision. Additional fields can distinguish more. -/
theorem necessary_distinction {Output : Type} (token : Key)
    (send : Valid → Output) (recover : Output → Bool)
    (accurate : ∀ n, recover (send n) = decisionBit n.val) (l r : Valid)
    (same : send l = send r) : reply token l.val = reply token r.val :=
  (exactly_one_decision _ _ _).mpr
    ((accurate l).symm.trans ((congrArg recover same).trans (accurate r)))

theorem index_adds_information (token : Key) :
    reply token Composition.Reset.ready = reply token refused ∧
    nextID Composition.Reset.ready ≠ nextID refused := by
  obtain ⟨_,_,a,b,c⟩ := private_refusal
  exact ⟨(exactly_one_decision _ _ _).mpr (a.trans b.symm), by omega⟩

/-- A hidden earlier refusal changes an identifier INSIDE the next
    visible record. Filtering rows then exposes distinct catalogs. -/
theorem visible_id_gap :
    let left := SelfMaking.intake Composition.Reset.lib Composition.Reset.ready Composition.Reset.second
    let right := SelfMaking.intake Composition.Reset.lib refused Composition.Reset.second
    respond caller (listing left) .context ≠ respond caller (listing right) .context := by
  decide +kernel

end Ledger

end Confidentiality

#print axioms Confidentiality.permitted
#print axioms Confidentiality.hidden_insert
#print axioms Confidentiality.shared
#print axioms Confidentiality.both_filters
#print axioms Confidentiality.narrower
#print axioms Confidentiality.erase_hidden
#print axioms Confidentiality.private_iff_one
#print axioms Confidentiality.private_iff_projection
#print axioms Confidentiality.exposed_iff
#print axioms Confidentiality.visible_entry
#print axioms Confidentiality.visible_edge
#print axioms Confidentiality.visible_field
#print axioms Confidentiality.visible_document
#print axioms Confidentiality.same_catalog
#print axioms Confidentiality.shared_disclosure
#print axioms Confidentiality.keys_exact
#print axioms Confidentiality.route_exact
#print axioms Confidentiality.same_target
#print axioms Confidentiality.both_orders
#print axioms Confidentiality.all_answers
#print axioms Confidentiality.all_hidden_edits
#print axioms Confidentiality.missing_or_withheld
#print axioms Confidentiality.visible_path
#print axioms Confidentiality.derived
#print axioms Confidentiality.exact_for_queries
#print axioms Confidentiality.adaptive
#print axioms Confidentiality.summary
#print axioms Confidentiality.delegated
#print axioms Confidentiality.restricted_by_agent
#print axioms Confidentiality.no_event
#print axioms Confidentiality.follow_projection
#print axioms Confidentiality.stream
#print axioms Confidentiality.Desk.indistinguishable
#print axioms Confidentiality.Desk.all_questions
#print axioms Confidentiality.Desk.useful
#print axioms Confidentiality.Desk.before_filtering
#print axioms Confidentiality.Desk.parent_alone
#print axioms Confidentiality.Desk.broader_agent
#print axioms Confidentiality.Desk.revocation_has_a_boundary
#print axioms Confidentiality.Desk.no_placeholder_events
#print axioms Confidentiality.conflict
#print axioms Confidentiality.limited_release
#print axioms Confidentiality.Ledger.reachable
#print axioms Confidentiality.Ledger.private_spending
#print axioms Confidentiality.Ledger.no_exact_private_outcome
#print axioms Confidentiality.Ledger.private_refusal
#print axioms Confidentiality.Ledger.no_exact_private_index
#print axioms Confidentiality.Ledger.across_readers
#print axioms Confidentiality.Ledger.reading_cannot_decide
#print axioms Confidentiality.Ledger.exactly_one_decision
#print axioms Confidentiality.Ledger.necessary_distinction
#print axioms Confidentiality.Ledger.index_adds_information
#print axioms Confidentiality.Ledger.visible_id_gap
