-- SPDX-License-Identifier: MPL-2.0

import Composition

/- Can the reader change too? This host study preserves the six-rule
   semantics of Composition. The release-to-reader binding, the Lean
   kernel, typed record primitives and ordered transfer are external. -/
namespace Replacement

open Composition SelfMaking
open Succession (target)
open Succession.Catalog (values named closed reader)
open Succession.Revision (required retains judge)

/-- Logical history, including the full questions behind refusals. -/
structure History where
  rows : Node
  audit : List Receipt

def append (h : History) (e : Receipt) : History :=
  ⟨h.rows ++ [e.result], h.audit ++ [e]⟩

/-- An implementation owns the representation, the admission decision,
    the resulting receipt, and the choice of the next active version.
    The old reader makes those decisions before the transfer. -/
structure Reader where
  store : History → History
  restore : History → History
  decide : String → History → Proposal → Receipt × String

def answer (v : String) (n : Node) (p : Proposal) (yes : Bool) : Receipt :=
  let r := Whole.candidate n p
  ⟨v, r, if yes then r else Whole.refusal n p, yes⟩

def spec (books : Books) (keep : Floor) (v : String) (n : Node) (p : Proposal) : Receipt :=
  let r := Whole.candidate n p
  answer v n p (core n r && gate books keep v n r)

def successor (v : String) (e : Receipt) : String :=
  if e.result.kind = "upgrade" then target e.result else v

/-- Local proof obligations. No trace theorem is assumed. In particular
    the obligations apply to every possible later proposal, including
    the next attempt to replace this reader. -/
structure Implements (books : Books) (keep : Floor) (m : Reader) : Prop where
  roundTrip : ∀ h, m.restore (m.store h) = h
  localStep : ∀ v h p,
    let e := spec books keep v h.rows p
    m.decide v (m.store h) p = (e, successor v e)

def original (books : Books) (keep : Floor) : Reader :=
  ⟨id, id, fun v h p =>
    let e := spec books keep v h.rows p
    (e, successor v e)⟩

theorem original_correct (books : Books) (keep : Floor) :
    Implements books keep (original books keep) :=
  ⟨fun _ => rfl, fun _ _ _ => rfl⟩

namespace Backward

/-- The second reader stores newest first. It sums charges by folding
    directly over the stored rows, including rows retired from holdings. -/
def flip (h : History) : History := ⟨h.rows.reverse, h.audit.reverse⟩

def tally (rows : Node) (g : Nat) (acc : Nat) : Nat :=
  rows.foldl (fun a r => a + bill g r) acc

theorem tally_correct (n : Node) (g acc : Nat) :
    tally n.reverse g acc = acc + spent n g := by
  induction n with
  | nil => simp [tally, spent]
  | cons r rs ih =>
    unfold tally at ih ⊢
    rw [List.reverse_cons, List.foldl_append, ih, List.foldl_cons, List.foldl_nil]
    have hs : spent (r :: rs) g = bill g r + spent rs g := by simp [spent]
    rw [hs]
    omega

def within (recent : Node) (n : Node) (r : Record) : Bool :=
  let cost := units r
  let remaining := limit n (pool r) - tally recent (pool r) 0
  cost != 0 && cost ≤ remaining

theorem within_correct (n : Node) (r : Record) :
    within n.reverse n r = affordable n r := by
  apply Bool.eq_iff_iff.mpr
  simp only [within, affordable, tally_correct, Bool.and_eq_true,
    decide_eq_true_eq, bne_iff_ne]
  omega

/-- Search for a lost obligation. This code also checks the next
    replacement. -/
def lost (keep : Floor) (prior next : Node) : Bool :=
  keep.any fun q => required prior q && !required next q

theorem lost_correct (keep : Floor) (prior next : Node) :
    (!lost keep prior next) = retains keep prior next := by
  induction keep with
  | nil => rfl
  | cons q qs ih =>
    unfold lost retains at ih ⊢
    rw [List.any_cons, List.all_cons, Bool.not_or, ih, Bool.not_and, Bool.not_not]

/-- Check the destination first on an upgrade. Ordinary permissions are
    checked against the denial list before the underlying record check. -/
def policy (books : Books) (keep : Floor) (v : String) (n : Node) (r : Record) : Bool :=
  let old := books v
  let next := books (target r)
  if r.kind = "upgrade" then
    !lost keep old next && (named next "check" (target r)).isSome && closed next &&
    match named old "check" v with
    | none => false
    | some d =>
      (named old "check" (target r)).isSome &&
      (values d "next").contains (target r) &&
      values r "check" == [target r] && closed old
  else
    match named old "check" v with
    | none => false
    | some d => !(values d "deny").contains r.kind && Whole.check n r

theorem policy_correct (books : Books) (keep : Floor) (v : String) (n : Node) (r : Record) :
    policy books keep v n r = judge books keep v n r := by
  unfold policy judge reader
  cases chosen : named (books v) "check" v <;> by_cases up : r.kind = "upgrade" <;>
    simp [up, chosen, lost_correct, Bool.and_assoc, Bool.and_comm, Bool.and_left_comm]

/-- For work test the budget first. For control records use the same
    evidence primitives as the first reader. -/
def evidenceCheck (recent : Node) (v : String) (n : Node) (r : Record) : Bool :=
  if work r then
    within recent n r && walk n r none (path r) && measured n v && Whole.byPart n r
  else if r.kind == "removal" then
    (measured n r.writer || Whole.byPerson n r) && measured n v
  else if r.kind == "description" then
    values r "part" == [r.writer] && measured n r.writer && measured n v
  else if r.kind == "upgrade" then
    measured n (target r) && measured n v && values r "check" == [target r]
  else true

theorem evidence_correct (v : String) (n : Node) (r : Record) :
    evidenceCheck n.reverse v n r = guard v n r := by
  by_cases w : work r = true
  · simp [evidenceCheck, Composition.guard, w, within_correct, Bool.and_comm, Bool.and_left_comm, Bool.and_assoc]
  by_cases u : r.kind = "upgrade"
  · simp [evidenceCheck, Composition.guard, w, u, Bool.and_comm, Bool.and_left_comm, Bool.and_assoc]
  by_cases d : r.kind = "description"
  · simp [evidenceCheck, Composition.guard, w, d, Bool.and_comm, Bool.and_assoc]
  by_cases rem : r.kind = "removal"
  · simp [evidenceCheck, Composition.guard, w, rem, Bool.and_comm, Bool.or_comm]
  simp [evidenceCheck, Composition.guard, w, rem, d, u]

def evaluate (books : Books) (keep : Floor) (v : String) (stored : History) (p : Proposal) :
    Receipt × String :=
  let recent := stored.rows
  let n := recent.reverse
  let r := Whole.candidate n p
  let yes := evidenceCheck recent v n r && policy books keep v n r && core n r
  let next := if yes && r.kind == "upgrade" then target r else v
  (answer v n p yes, next)

theorem next_correct (v : String) (n : Node) (p : Proposal) (yes : Bool) :
    (if yes && (Whole.candidate n p).kind == "upgrade" then target (Whole.candidate n p) else v) =
    successor v (answer v n p yes) := by
  cases yes <;> simp [successor, answer, Whole.refusal]

def reader2 (books : Books) (keep : Floor) : Reader :=
  ⟨flip, flip, evaluate books keep⟩

theorem certified (books : Books) (keep : Floor) :
    Implements books keep (reader2 books keep) := by
  constructor
  · intro h
    simp [reader2, flip]
  · intro v h p
    simp only [reader2, flip, evaluate, List.reverse_reverse, next_correct,
      policy_correct, evidence_correct, spec, gate]
    simp only [Bool.and_comm, Bool.and_left_comm]

end Backward

/-- The release supplies the association of versions to readers. A proof
    is required for every implementation in it, including the first. -/
structure Registry (books : Books) (keep : Floor) where
  lookup : String → Reader
  proof : ∀ v, Implements books keep (lookup v)

def choose (books : Books) (keep : Floor) (back : String → Bool) : Registry books keep where
  lookup := fun v => if back v then Backward.reader2 books keep else original books keep
  proof := by
    intro v
    split
    · exact Backward.certified _ _
    · exact original_correct _ _

structure Machine where
  active : String
  saved : History

variable {books : Books} {keep : Floor} (reg : Registry books keep)

def pack (h : History) : Machine :=
  let v := inForce h.rows
  ⟨v, (reg.lookup v).store h⟩

def readBack (m : Machine) := (reg.lookup m.active).restore m.saved

def consult (m : Machine) (p : Proposal) :=
  (reg.lookup m.active).decide m.active m.saved p

/-- Only the incumbent evaluates the pending proposal. Even on upgrade
    the incoming reader first receives the committed decision. -/
def step (m : Machine) (p : Proposal) : Machine :=
  let (e, next) := consult reg m p
  let h := append (readBack reg m) e
  ⟨next, (reg.lookup next).store h⟩

def execute (m : Machine) (ps : List Proposal) : Machine := ps.foldl (step reg) m

theorem stored (h : History) : readBack reg (pack reg h) = h :=
  (reg.proof _).roundTrip h

theorem evaluated (h : History) (p : Proposal) :
    let e := receipt (gate books keep) h.rows p
    consult reg (pack reg h) p = (e, successor (inForce h.rows) e) :=
  (reg.proof _).localStep _ h p

/-- Version selection by the old decision agrees with version selection
    from the resulting history, including refusals of upgrades. -/
theorem latest {lib : Library} {n : Node} (h : SelfMaking.Reachable lib n) (x : Record) :
    inForce (n ++ [x]) = if x.kind = "upgrade" then target x else inForce n := by
  by_cases up : x.kind = "upgrade"
  · simp [inForce, List.reverse_append, up, target]
  · rw [ite_eq_right up]
    apply inForce_append_other _ (by simpa using up)
    obtain ⟨root,keys,measurer,v,rest,rfl⟩ := starts_with_rules h
    exact ⟨_,rest,rfl,rfl⟩

theorem one_step {h : History} (ok : SelfMaking.Reachable (gate books keep) h.rows)
    (p : Proposal) :
    step reg (pack reg h) p =
      pack reg ⟨SelfMaking.intake (gate books keep) h.rows p,
        h.audit ++ [receipt (gate books keep) h.rows p]⟩ := by
  have agree := evaluated reg h p
  dsimp only at agree
  unfold step
  rw [agree, stored, transition]
  simp only [pack, append, latest ok, successor]

/-- The reference functions of the previous study appear on the right
    of this theorem. They are never called by the transfer mechanism. -/
theorem simulate {h : History} (ok : SelfMaking.Reachable (gate books keep) h.rows)
    (ps : List Proposal) :
    execute reg (pack reg h) ps =
      pack reg ⟨run (gate books keep) h.rows ps, h.audit ++ journal (gate books keep) h.rows ps⟩ := by
  induction ps generalizing h with
  | nil => simp [execute, run, journal]
  | cons p ps ih =>
    change execute reg (step reg (pack reg h) p) ps = _
    rw [one_step reg ok, ih (SelfMaking.Reachable.step p ok)]
    simp [run, journal, List.append_assoc]

def live (base : Node) (ps : List Proposal) := execute reg (pack reg ⟨base, []⟩) ps

theorem at_prefix {base : Node} (ok : SelfMaking.Reachable (gate books keep) base)
    (ps : List Proposal) :
    live reg base ps = pack reg ⟨run (gate books keep) base ps, journal (gate books keep) base ps⟩ := by
  simpa [live] using simulate reg (h := ⟨base, []⟩) ok ps

theorem unchanged_history {base : Node} (ok : SelfMaking.Reachable (gate books keep) base)
    (ps : List Proposal) :
    readBack reg (live reg base ps) =
      ⟨run (gate books keep) base ps, journal (gate books keep) base ps⟩ := by
  rw [at_prefix reg ok, stored]

/-- The same policy schedule, with a different assignment of readers
    in each release. This compares complete receipts and rows, including refusals. -/
theorem interchangeable (other : Registry books keep) {base : Node}
    (ok : SelfMaking.Reachable (gate books keep) base) (ps : List Proposal) (p : Proposal) :
    readBack reg (live reg base ps) = readBack other (live other base ps) ∧
    consult reg (live reg base ps) p = consult other (live other base ps) p := by
  rw [unchanged_history reg ok, unchanged_history other ok, at_prefix reg ok, at_prefix other ok,
      evaluated, evaluated]
  exact ⟨rfl,rfl⟩

/-- At every reachable point any actual change of reader version needs
    the exact accepted upgrade, predecessor authorization and both images.
    A rejected question has no vote in choosing its successor. -/
structure Handoff (m : Machine) (p : Proposal) : Prop where
  active : m.active = inForce (readBack reg m).rows
  previous : AtCut books keep (readBack reg m).rows
  oldDecision : Decision books keep (readBack reg m).rows p (consult reg m p).1
  preserved : readBack reg (step reg m p) = append (readBack reg m) (consult reg m p).1
  change : (step reg m p).active ≠ m.active →
    let e := (consult reg m p).1
    e.accepted = true ∧ e.question.kind = "upgrade" ∧
    (step reg m p).active = target e.question ∧
    Upgrade books (readBack reg m).rows e.question

theorem transfer {h : History} (ok : SelfMaking.Reachable (gate books keep) h.rows)
    (ground : Ground books keep h.rows) (p : Proposal) :
    Handoff reg (pack reg h) p := by
  have answered := evaluated reg h p
  dsimp only at answered
  have verdict := decision ok ground p
  refine ⟨?_, ?_, ?_, ?_, ?_⟩
  · rw [stored]; rfl
  · rw [stored]; exact at_cut ok ground
  · rw [stored, answered]; exact verdict
  · rw [one_step reg ok, stored, stored, answered, transition]; rfl
  · unfold step
    rw [answered, stored]
    let e := receipt (gate books keep) h.rows p
    change successor (inForce h.rows) e ≠ inForce h.rows →
      e.accepted = true ∧ e.question.kind = "upgrade" ∧
      successor (inForce h.rows) e = target e.question ∧ Upgrade books h.rows e.question
    unfold successor
    split
    · rename_i up
      intro _
      have accepted : e.accepted = true := by
        cases yes : e.accepted with
        | true => rfl
        | false =>
          have refused : e.result = Whole.refusal h.rows p := (verdict.refusal yes).1
          rw [refused] at up
          simp [Whole.refusal] at up
      obtain ⟨result, auth⟩ := verdict.success accepted
      change e.result = e.question at result
      rw [result] at up ⊢
      exact ⟨accepted, up, rfl, auth.upgrade up⟩
    · exact fun diff => False.elim (diff rfl)

/-- Both sides of the transfer are real reader executions. A release
    may select different algorithms at each version. -/
structure Continuity (base : Node) (ps : List Proposal) : Prop where
  laws : Six books keep base ps
  everyPrefix : ∀ first later : List Proposal, ps = first ++ later →
    let m := live reg base first
    let before := readBack reg m
    let final := readBack reg (live reg base ps)
    before = ⟨run (gate books keep) base first, journal (gate books keep) base first⟩ ∧
    (∀ p, Handoff reg m p) ∧
    (∀ g grant, before.rows.find g = some grant →
      limit final.rows g = limit before.rows g ∧
      spent ((final.audit.drop before.audit.length).map Receipt.result) g +
        left final.rows g = left before.rows g)

theorem through_replacements (root : String) (keys : List String) (measurer v : String)
    (seed : Ground books keep [rules root keys measurer v]) (ps : List Proposal) :
    Continuity reg [rules root keys measurer v] ps := by
  let base := [rules root keys measurer v]
  let lib := gate books keep
  have ok : SelfMaking.Reachable lib base := .start _ _ _ _
  have six := through_time_and_across_scale root keys measurer v seed ps
  refine ⟨six, ?_⟩
  intro first later splitAt m before final
  obtain ⟨reachable,same⟩ := run_reachable ok first
  have ground : Ground books keep (run lib base first) :=
    ⟨seed.1, fun q kept => by rw [same]; exact seed.2 q kept⟩
  have knownBefore : before = ⟨run lib base first, journal lib base first⟩ :=
    unchanged_history reg ok first
  have knownFinal : final = ⟨run lib base ps, journal lib base ps⟩ :=
    unchanged_history reg ok ps
  refine ⟨knownBefore, ?_, ?_⟩
  · intro p
    unfold m
    rw [at_prefix reg ok]
    exact transfer reg reachable ground p
  · intro g grant
    rw [knownBefore, knownFinal]
    dsimp only
    intro found
    have ledger := six.forEveryCut first later splitAt
    have exactLog : journal lib base ps =
        journal lib base first ++ journal lib (run lib base first) later := ledger.2.1
    rw [exactLog, List.drop_left]
    exact ledger.2.2.1 g grant found

/-- A successor may be proved against a predecessor without unfolding
    the first implementation. Evaluate both on the SAME policy version
    and logical history. Different private encodings are permitted. -/
structure Replaces (prior next : Reader) : Prop where
  lossless : ∀ h, next.restore (next.store h) = h
  same : ∀ v h p, next.decide v (next.store h) p = prior.decide v (prior.store h) p

theorem pass_on {prior next : Reader} (previous : Implements books keep prior)
    (change : Replaces prior next) : Implements books keep next := by
  refine ⟨change.lossless, ?_⟩
  intro v h p
  rw [change.same]
  exact previous.localStep v h p

theorem pair {prior next : Reader} (a : Implements books keep prior)
    (b : Implements books keep next) : Replaces prior next :=
  ⟨b.roundTrip, fun v h p => (b.localStep v h p).trans (a.localStep v h p).symm⟩

/-- Only the root needs a proof directly against the semantics. These
    links are mathematical evidence, separate from the signed authority
    to activate a given version. -/
inductive Lineage (books : Books) (keep : Floor) : Reader → Prop where
  | start {m} : Implements books keep m → Lineage books keep m
  | extend {m next} : Lineage books keep m → Replaces m next → Lineage books keep next

theorem inherited_contract {m : Reader} (chain : Lineage books keep m) :
    Implements books keep m := by
  induction chain with
  | start proof => exact proof
  | extend _ evidence ih => exact pass_on ih evidence

def fromLineage (readers : String → Reader)
    (chain : ∀ v, Lineage books keep (readers v)) : Registry books keep :=
  ⟨readers, fun v => inherited_contract (chain v)⟩

theorem successive_readers (readers : String → Reader)
    (chain : ∀ v, Lineage books keep (readers v))
    (root : String) (keys : List String) (measurer v : String)
    (seed : Ground books keep [rules root keys measurer v]) (ps : List Proposal) :
    Continuity (fromLineage readers chain) [rules root keys measurer v] ps :=
  through_replacements _ root keys measurer v seed ps

/-- A proposed replacement cannot change the incumbent's pending answer
    by changing the implementation filed for a different version. -/
theorem only_incumbent (other : Registry books keep) (m : Machine) (p : Proposal)
    (same : reg.lookup m.active = other.lookup m.active) :
    consult reg m p = consult other m p := by
  simp only [consult, same]

namespace Example
open Composition.Reset (ready setup paid first second erase grantTo nonempty_start)
open Succession.Example (revised floor start change)

def mixed : Registry revised floor := choose revised floor (fun v => v == "B")

theorem any_requests (ps : List Proposal) : Continuity mixed start ps :=
  through_replacements mixed "root" ["owner"] "measurer" "A" nonempty_start ps

def switch := change "B"
def retire := erase "one" (ready.length + 1)
def before := run (gate revised floor) start (setup ++ [first, switch])
def after := SelfMaking.intake (gate revised floor) before retire

theorem actual_history :
    SelfMaking.Reachable (gate revised floor) before ∧
    SelfMaking.Reachable (gate revised floor) after := by
  have initial : SelfMaking.Reachable (gate revised floor) start := .start _ _ _ _
  have past : SelfMaking.Reachable (gate revised floor) before :=
    (run_reachable initial (setup ++ [first, switch])).1
  exact ⟨past, .step retire past⟩

/-- A faulty candidate uses current holdings to reconstruct spending.
    It retains the entire audit and returns exact receipts otherwise. -/
def forgetful : Reader where
  store := id
  restore := id
  decide := fun v h p =>
    let n := h.rows
    let r := Whole.candidate n p
    let yes := core n r && (judge revised floor v n r &&
      Backward.evidenceCheck (Holds.holds n).reverse v n r)
    let e := answer v n p yes
    (e,successor v e)

theorem agrees_while_all_held (h : History) (all : Holds.holds h.rows = h.rows)
    (v : String) (p : Proposal) :
    forgetful.decide v h p = (original revised floor).decide v h p := by
  simp only [forgetful, all, Backward.evidence_correct, original, spec, gate]

set_option maxRecDepth 16000
set_option maxHeartbeats 6000000

/-- The bad candidate agrees on every possible next request right
    after a genuine signed upgrade, even the removal that exposes it. -/
theorem all_next_requests (audit : List Receipt) (p : Proposal) :
    forgetful.decide "B" ⟨before, audit⟩ p =
    (original revised floor).decide "B" ⟨before, audit⟩ p := by
  apply agrees_while_all_held
  change Holds.holds before = before
  decide +kernel

def realAudit := journal (gate revised floor) start (setup ++ [first,switch,retire])

theorem later_disagreement :
    (receipt (gate revised floor) ready first).accepted = true ∧
    (receipt (gate revised floor) paid switch).accepted = true ∧
    inForce before = "B" ∧
    (receipt (gate revised floor) before retire).accepted = true ∧
    inForce after = "B" ∧ left after 2 = 0 ∧
    (spec revised floor "B" after second).accepted = false ∧
    (forgetful.decide "B" ⟨after, realAudit⟩ second).1.accepted = true := by
  decide +kernel

theorem no_certificate : ¬ Implements revised floor forgetful := by
  intro cert
  have stepEq := cert.localStep "B" ⟨after, realAudit⟩ second
  have disagree := later_disagreement.2.2.2.2.2.2
  have wrong := disagree.2
  change (forgetful.decide "B" (forgetful.store ⟨after, realAudit⟩) second).1.accepted = true at wrong
  rw [stepEq] at wrong
  exact Bool.false_ne_true (disagree.1.symm.trans wrong)

/-- The faulty reader is wrong on the exact state produced by certified
    execution, without deleting any past receipts to make the example. -/
theorem present_at_failure :
    readBack mixed (live mixed start (setup ++ [first,switch,retire])) = ⟨after, realAudit⟩ := by
  have initial : SelfMaking.Reachable (gate revised floor) start := .start _ _ _ _
  rw [unchanged_history mixed initial]
  have split : setup ++ [first,switch,retire] = (setup ++ [first,switch]) ++ [retire] := by
    simp
  unfold realAudit
  rw [split, run_append]
  rfl

def underB := live mixed start (setup ++ [first,switch])
def trialGrant := grantTo "another" [("limit","1")]
def results (ps : List Proposal) :=
  ((readBack mixed (live mixed start (setup ++ ps))).audit.drop setup.length).map fun e =>
    (e.version, e.accepted)

/-- A uses the original reader. B uses the backward reader. B authorizes
    C, which uses the original reader again. The catalog changes too. -/
theorem changes_twice :
    underB.active = "B" ∧
    (underB.saved.rows.head?.map Record.kind) = some "upgrade" ∧
    ((readBack mixed underB).rows.head?.map Record.kind) = some "rules" ∧
    results [first, switch, retire, second, change "C", second] =
      [("A",true),("A",true),("B",true),("B",false),("B",true),("C",false)] ∧
    results [switch, second] = [("A",true),("B",true)] ∧
    results [trialGrant,switch,trialGrant,change "C",trialGrant] =
      [("A",true),("A",true),("B",false),("B",true),("C",true)] := by
  decide +kernel

theorem no_lineage : ¬ Lineage revised floor forgetful :=
  fun chain => no_certificate (inherited_contract chain)

end Example

namespace Contrast

/-- This candidate erases the audit at import. Its decisions still
    agree completely for every question and every logical input. -/
def eraseAudit (books : Books) (keep : Floor) : Reader :=
  { original books keep with store := fun h => ⟨h.rows, []⟩ }

theorem matching_decisions (books : Books) (keep : Floor) (v : String)
    (h : History) (p : Proposal) :
    let m := eraseAudit books keep
    m.decide v (m.store h) p = (original books keep).decide v h p := by
  rfl

theorem audit_disappears (books : Books) (keep : Floor)
    (h : History) (nonempty : h.audit ≠ []) :
    let m := eraseAudit books keep
    m.restore (m.store h) ≠ h := by
  intro m equality
  exact nonempty (congrArg History.audit equality).symm

theorem decisions_alone_insufficient (books : Books) (keep : Floor) :
    ¬ Lineage books keep (eraseAudit books keep) := by
  intro chain
  let question : Proposal := ⟨"rules", [], .record 1, "part"⟩
  let base := [rules "root" ["owner"] "measurer" "A"]
  let lib := gate books keep
  let h := History.mk (run lib base [question]) (journal lib base [question])
  exact audit_disappears books keep h (by simp [h, journal]) ((inherited_contract chain).roundTrip h)

end Contrast

end Replacement

#print axioms Replacement.original_correct
#print axioms Replacement.Backward.tally_correct
#print axioms Replacement.Backward.within_correct
#print axioms Replacement.Backward.lost_correct
#print axioms Replacement.Backward.policy_correct
#print axioms Replacement.Backward.evidence_correct
#print axioms Replacement.Backward.next_correct
#print axioms Replacement.Backward.certified
#print axioms Replacement.stored
#print axioms Replacement.evaluated
#print axioms Replacement.latest
#print axioms Replacement.one_step
#print axioms Replacement.simulate
#print axioms Replacement.at_prefix
#print axioms Replacement.unchanged_history
#print axioms Replacement.interchangeable
#print axioms Replacement.transfer
#print axioms Replacement.through_replacements
#print axioms Replacement.pass_on
#print axioms Replacement.pair
#print axioms Replacement.inherited_contract
#print axioms Replacement.successive_readers
#print axioms Replacement.only_incumbent
#print axioms Replacement.Example.any_requests
#print axioms Replacement.Example.actual_history
#print axioms Replacement.Example.agrees_while_all_held
#print axioms Replacement.Example.all_next_requests
#print axioms Replacement.Example.later_disagreement
#print axioms Replacement.Example.no_certificate
#print axioms Replacement.Example.present_at_failure
#print axioms Replacement.Example.changes_twice
#print axioms Replacement.Example.no_lineage
#print axioms Replacement.Contrast.matching_decisions
#print axioms Replacement.Contrast.audit_disappears
#print axioms Replacement.Contrast.decisions_alone_insufficient
