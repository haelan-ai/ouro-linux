-- SPDX-License-Identifier: MPL-2.0

import Succession

/- Joint model over the Ring model. All records belong to one ordered
   history. The version catalog, protection list and first reader are fixed inputs.
   Trust in the seed and authenticity of writers and evidence are external.
   "Work" counts admissions. Physical delivery is outside this model. -/
namespace Composition
open SelfMaking
open Succession.Catalog (values)

abbrev Books := String → Node
abbrev Floor := List Succession.Revision.Requirement

/- Model limits in the older predicates, with no claim about the OS. -/
namespace Contrast

def selfReport (author op : String) : Record :=
  { id := 1, kind := "description", writer := author, source := .record 1,
    fields := [("part", author), ("kind", op)] }

def owns (n : Node) (who op : String) : Bool :=
  (Holds.holds n).any fun d => d.kind == "description" && d.writer == who &&
    values d "part" == [who] && (values d "kind").contains op

/-- Both descriptions name their authors. A second part also names
    the first. The two existential witnesses can be different. -/
theorem separate_witnesses :
    let a := selfReport "A" "read"
    let b := { selfReport "B" "write" with
      id := 2
      fields := [("part", "B"), ("part", "A"), ("kind", "write")] }
    Whole.describes [a,b] "A" "write" = true ∧ owns [a,b] "A" "write" = false := by
  decide

theorem refusals_lose_detail :
    let x : Proposal := { kind := "work", writer := "A", source := .record 1,
                          fields := [("target", "one")] }
    let y := { x with fields := [("target", "two")] }
    Whole.candidate [] x ≠ Whole.candidate [] y ∧ Whole.refusal [] x = Whole.refusal [] y := by
  decide
end Contrast

/-- Accept a single-valued field only if it occurs exactly once. -/
def one (r : Record) (key : String) : Option String :=
  match values r key with
  | [x] => some x
  | _ => none

/-- Use a kernel-reducible decimal reader. A malformed or missing field
    yields zero. Positive charges, limits and root IDs exclude this case. -/
def number (r : Record) (key : String) : Nat :=
  let digits := ((one r key).getD "").toList
  if digits.all (fun d => '0' ≤ d && d ≤ '9') then
    digits.foldl (fun acc d => acc * 10 + (d.toNat - '0'.toNat)) 0
  else 0

/-- A unit is a unit of the operation named in the signed root grant.
    All kinds outside this closed list of control records count as work. -/
def work (r : Record) : Bool :=
  !["rules","refusal","grant","measurement","release","description","removal","upgrade"].contains r.kind

def pool (r : Record) : Nat := number r "grant"
def units (r : Record) : Nat := number r "units"

def limit (n : Node) (g : Nat) : Nat :=
  match n.find g with
  | some r => if r.kind == "grant" then number r "limit" else 0
  | none => 0

def bill (g : Nat) (r : Record) : Nat :=
  if work r && pool r == g then units r else 0

/-- Count the entire history. Removing an effect does not undo its cost. -/
def spent (n : Node) (g : Nat) := (n.map (bill g)).sum
def left (n : Node) (g : Nat) := limit n g - spent n g

def affordable (n : Node) (r : Record) : Bool :=
  0 < units r && spent n (pool r) + units r ≤ limit n (pool r)

/-- The same identity and digest must be present in the live measurement
    and a trusted release. The host binds each part to its running image.
    The strings in this model are uninterpreted identities. -/
def evidence (n : Node) (who : String) (m s : Record) : Bool :=
  m.kind == "measurement" && values m "part" == [who] &&
  Whole.isMeasurer n m.writer && m.source == Source.signed m.writer &&
  s.kind == "release" && values s "part" == [who] && Whole.byPerson n s &&
  match one m "hash" with
  | none => false
  | some digest => !digest.isEmpty && one s "hash" == some digest

def measured (n : Node) (who : String) : Bool :=
  (Holds.holds n).any fun m => (Holds.holds n).any (evidence n who m)

/-- A single signed root grant gives a principal the specified operation
    and subject. Every further edge requires its own live signed grant
    on the same root, with both endpoints named. Local naming grants
    nothing. A request can suggest a path but cannot certify any edge. -/
def boundTo (n : Node) (r g : Record) (who : String) : Bool :=
  g.kind == "grant" && Whole.byPerson n g && values g "part" == [who] &&
  values g "kind" == [r.kind] &&
  match one r "target" with
  | some t => !t.isEmpty && values g "target" == [t]
  | none => false

def edge (n : Node) (r g : Record) (parent : Option String) : Bool :=
  match parent with
  | none => n.find (pool r) == some g && values g "from" == [] &&
        values g "grant" == [] && number g "limit" > 0
  | some p => values g "from" == [p] && number g "grant" == pool r &&
        values g "limit" == []

def link (n : Node) (r : Record) (parent : Option String) (who : String) : Bool :=
  (Holds.holds n).any fun g => boundTo n r g who && edge n r g parent

def path (r : Record) := values r "via" ++ [r.writer]

def walk (n : Node) (r : Record) : Option String → List String → Bool
  | _, [] => true
  | parent, who :: rest =>
    Contrast.owns n who r.kind && measured n who && link n r parent who &&
    walk n r (some who) rest

/-- Control records use the appropriate prior evidence. The original
    core and revision judge still run for every candidate. The registered
    rule versions are data. Their names also require measured evidence
    before activation and use for work. Root setup uses the first reader. -/
def guard (v : String) (n : Node) (r : Record) : Bool :=
  if work r then
    Whole.byPart n r && measured n v && walk n r none (path r) && affordable n r
  else if r.kind == "upgrade" then
    values r "check" == [Succession.target r] && measured n v && measured n (Succession.target r)
  else if r.kind == "description" then
    measured n v && measured n r.writer && values r "part" == [r.writer]
  else if r.kind == "removal" then
    measured n v && (Whole.byPerson n r || measured n r.writer)
  else true

def gate (books : Books) (keep : Floor) (v : String) : Check := fun n r =>
  Succession.Revision.judge books keep v n r && guard v n r

variable {books : Books} {keep : Floor} {n : Node} {r : Record}

theorem refinement {q : Succession.Revision.Requirement} (hq : q ∈ keep) :
    Succession.Obligations (gate books keep) (Succession.Revision.invariant books q) := by
  have law := Succession.Revision.obligations books hq
  constructor
  · intro v before row ok up h
    simp only [gate, Bool.and_eq_true] at h
    exact law.successor _ _ _ ok up h.1
  · intro v before row ok ordinary h
    simp only [gate, Bool.and_eq_true] at h
    exact law.ordinary _ _ _ ok ordinary h.1

/-- The additional checks preserve the earlier admission obligations.
    A local refusal does not necessarily equal what its weaker judge would
    have written. Only the admissions refine the earlier model. The two
    logs may differ. -/
theorem inherited {q : Succession.Revision.Requirement} (hq : q ∈ keep)
    (hist : Reachable (gate books keep) n)
    (seed : Succession.Revision.invariant books q (initial n))
    (i : Nat) (pos : 0 < i) (bound : i ≤ n.length) :
    Succession.Revision.invariant books q (inForce (n.take i)) :=
  Succession.every_prefix (refinement hq) hist seed i pos bound

def Described (n : Node) (who op : String) : Prop :=
  ∃ d ∈ Holds.holds n, d.kind = "description" ∧ d.writer = who ∧
    values d "part" = [who] ∧ op ∈ values d "kind"

def Matched (n : Node) (who : String) : Prop :=
  ∃ m ∈ Holds.holds n, ∃ s ∈ Holds.holds n,
    m.kind = "measurement" ∧ values m "part" = [who] ∧
    Whole.isMeasurer n m.writer = true ∧ m.source = .signed m.writer ∧
    s.kind = "release" ∧ values s "part" = [who] ∧ Whole.byPerson n s = true ∧
    ∃ digest, digest.isEmpty = false ∧ one m "hash" = some digest ∧ one s "hash" = some digest

theorem match_witness {who : String} (h : measured n who = true) : Matched n who := by
  obtain ⟨m, hm, hs⟩ := List.any_eq_true.mp h
  obtain ⟨s, hs, proof⟩ := List.any_eq_true.mp hs
  refine ⟨m, hm, s, hs, ?_⟩
  unfold evidence at proof
  cases hd : one m "hash" with
  | none => simp [hd] at proof
  | some digest =>
    simp only [hd, Bool.and_eq_true, Bool.not_eq_true', beq_iff_eq, and_assoc] at proof
    obtain ⟨a,b,c,d,e,f,g,h,i⟩ := proof
    exact ⟨a,b,c,d,e,f,g,digest,h,rfl,i⟩

/-- Each link has a live witness. The operation, subject and root stay
    fixed for the whole induction, including the final writer. -/
inductive Route (n : Node) (r : Record) : Option String → List String → Prop where
  | done (parent) : Route n r parent []
  | hop {parent who rest} (g : Record) (present : g ∈ Holds.holds n)
      (signedGrant : g.kind = "grant" ∧ Whole.byPerson n g = true)
      (scope : values g "part" = [who] ∧ values g "kind" = [r.kind] ∧
        ∃ t : String, t.isEmpty = false ∧ one r "target" = some t ∧ values g "target" = [t])
      (chain : edge n r g parent = true)
      (next : Route n r (some who) rest) : Route n r parent (who :: rest)

theorem walk_evidence {parent : Option String} {xs : List String}
    (h : walk n r parent xs = true) :
    Route n r parent xs ∧ (∀ who ∈ xs, Described n who r.kind ∧ Matched n who) := by
  induction xs generalizing parent with
  | nil => exact ⟨.done _, by simp⟩
  | cons who rest ih =>
    simp only [walk, Bool.and_eq_true] at h
    obtain ⟨⟨⟨own, image⟩, gateLink⟩, tail⟩ := h
    obtain ⟨route, all⟩ := ih tail
    obtain ⟨g, mem, ok⟩ := List.any_eq_true.mp gateLink
    simp only [Bool.and_eq_true] at ok
    refine ⟨.hop g mem ?_ ?_ ok.2 route, ?_⟩
    · have hb := ok.1
      simp only [boundTo, Bool.and_eq_true, beq_iff_eq] at hb
      exact hb.1.1.1
    · have hb := ok.1
      unfold boundTo at hb
      cases ht : one r "target" with
      | none => simp [ht] at hb
      | some t =>
        simp only [ht, Bool.and_eq_true, Bool.not_eq_true', beq_iff_eq] at hb
        exact ⟨hb.1.1.2, hb.1.2, t, hb.2.1, rfl, hb.2.2⟩
    · intro actor present
      rcases List.mem_cons.mp present with rfl | later
      · refine ⟨?_, match_witness image⟩
        simpa [Described, Contrast.owns, and_assoc] using own
      · exact all actor later

theorem live_root (route : Route n r none (path r)) :
    ∃ g ∈ Holds.holds n, n.find (pool r) = some g ∧ g.kind = "grant" ∧
      Whole.byPerson n g = true ∧ number g "limit" > 0 := by
  cases hp : path r with
  | nil => simp [path] at hp
  | cons who rest =>
    rw [hp] at route
    cases route with
    | hop g live signed _ chain _ =>
      simp only [edge, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at chain
      exact ⟨g, live, chain.1.1.1, signed.1, signed.2, chain.2⟩

theorem work_checked {v : String} (accepted : gate books keep v n r = true)
    (w : work r = true) :
    Whole.byPart n r = true ∧ measured n v = true ∧ walk n r none (path r) = true ∧
    0 < units r ∧ spent n (pool r) + units r ≤ limit n (pool r) := by
  simp only [gate, guard, w, ite_true, affordable, Bool.and_eq_true, and_assoc,
    decide_eq_true_eq] at accepted
  exact accepted.2

theorem spent_append (n extra : Node) (g : Nat) :
    spent (n ++ extra) g = spent n g + spent extra g := by
  simp [spent]

theorem fixed_limit {g : Nat} {old : Record} (found : n.find g = some old) (extra : Node) :
    limit (n ++ extra) g = limit n g := by
  unfold limit Node.find
  unfold Node.find at found
  rw [List.find?_append, found]
  rfl

theorem limit_le (n extra : Node) (g : Nat) : limit n g ≤ limit (n ++ extra) g := by
  cases h : n.find g with
  | some old => rw [fixed_limit h]; exact Nat.le_refl _
  | none => simp [limit, h]

/-- Multiple requests can be individually affordable against the same
    old balance. The induction step uses the balance at this intake. -/
theorem charge_bound (hist : Reachable (gate books keep) n) (g : Nat) :
    spent n g ≤ limit n g := by
  induction hist with
  | start => simp [spent, bill, work, rules, Whole.rules]
  | @step before p _ ih =>
    obtain ⟨x, eq, accepted⟩ := one_new_record (library := gate books keep) before p
    rw [eq, spent_append]
    apply Nat.le_trans _ (limit_le before [x] g)
    have singleton : spent [x] g = bill g x := by simp [spent]
    rw [singleton]
    rcases accepted with ⟨_, _, checked⟩ | rfl
    · unfold bill
      split
      · rename_i charge
        simp only [Bool.and_eq_true, beq_iff_eq] at charge
        rw [← charge.2]
        exact (work_checked checked charge.1).2.2.2.2
      · simpa using ih
    · simpa [bill, work, Whole.refusal] using ih

theorem conserved (hist : Reachable (gate books keep) n) (g : Nat) :
    spent n g + left n g = limit n g :=
  Nat.add_sub_of_le (charge_bound hist g)

/-- Even an arbitrary append cannot refund an existing grant, change its
    ceiling, or hide a prior charge. This includes revisions and removals. -/
theorem no_refund {g : Nat} {old : Record} (found : n.find g = some old) (extra : Node) :
    limit (n ++ extra) g = limit n g ∧ spent n g ≤ spent (n ++ extra) g ∧
    left (n ++ extra) g ≤ left n g := by
  unfold left
  rw [fixed_limit found, spent_append]
  omega

/-- The candidate is a record of the question, even for a refusal.
    It is never a member of the admitted node merely by appearing here.
    Its id names the decision slot. -/
structure Receipt where
  version : String
  question : Record
  result : Record
  accepted : Bool

abbrev Library := String → Check

def ask (r : Record) : Proposal := ⟨r.kind, r.fields, r.source, r.writer⟩

def receipt (lib : Library) (n : Node) (p : Proposal) : Receipt :=
  let r := Whole.candidate n p
  let yes := core n r && lib (inForce n) n r
  ⟨inForce n, r, if yes then r else Whole.refusal n p, yes⟩

def run (lib : Library) (n : Node) (ps : List Proposal) := ps.foldl (intake lib) n

def journal (lib : Library) (n : Node) : List Proposal → List Receipt
  | [] => []
  | p :: ps => receipt lib n p :: journal lib (intake lib n p) ps

theorem transition (lib : Library) (n : Node) (p : Proposal) :
    intake lib n p = n ++ [(receipt lib n p).result] := by
  unfold SelfMaking.intake receipt
  dsimp only
  split <;> rfl

theorem run_append (lib : Library) (n : Node) (ps qs : List Proposal) :
    run lib n (ps ++ qs) = run lib (run lib n ps) qs := by
  simp [run]

theorem journal_append (lib : Library) (n : Node) (ps qs : List Proposal) :
    journal lib n (ps ++ qs) = journal lib n ps ++ journal lib (run lib n ps) qs := by
  induction ps generalizing n with
  | nil => rfl
  | cons p ps ih =>
    simp only [List.cons_append, journal, ih]
    rfl

theorem replay (lib : Library) (n : Node) (ps : List Proposal) :
    (journal lib n ps).map (fun e => ask e.question) = ps ∧
    run lib n ps = n ++ (journal lib n ps).map Receipt.result := by
  induction ps generalizing n with
  | nil => simp [journal, run]
  | cons p ps ih =>
    obtain ⟨queries, results⟩ := ih (intake lib n p)
    constructor
    · simp only [journal, List.map_cons, queries]
      rfl
    · change run lib (intake lib n p) ps = _
      rw [results]
      conv => lhs; lhs; rw [transition]
      simp [journal, List.append_assoc]

theorem run_reachable {lib : Library} (h : Reachable lib n) (ps : List Proposal) :
    Reachable lib (run lib n ps) ∧ initial (run lib n ps) = initial n := by
  induction ps generalizing n with
  | nil => exact ⟨h,rfl⟩
  | cons p ps ih =>
    obtain ⟨reached, same⟩ := ih (.step p h)
    refine ⟨reached, same.trans ?_⟩
    obtain ⟨root, keys, measurer, v, rest, rfl⟩ := starts_with_rules h
    rw [transition]
    rfl

open Succession.Catalog Succession.Revision

def CatalogAt (book : Node) (q : Requirement) (v : String) : Prop :=
  (∃ d ∈ book, named book "check" v = some d ∧ conforms book d = true) ∧
  (∃ s ∈ book, named book "schema" s.kind = some s ∧
      s.kind = "schema" ∧ conforms book s = true) ∧
  required book q = true ∧
  (∀ r ∈ book, r.kind = q.1 → (values r q.2).isEmpty = false)

theorem catalog_at {q : Requirement} {book : Node} {v : String}
    (knownVersion : known book v) (req : required book q = true) : CatalogAt book q v := by
  obtain ⟨ok, existsCheck⟩ := knownVersion
  obtain ⟨check, found⟩ := Option.isSome_iff_exists.mp existsCheck
  have here := (named_in_book found).1
  refine ⟨⟨check, here, found, List.all_eq_true.mp ok _ here⟩,
    schema_describes_itself ok here, req, ?_⟩
  intro r mem rk
  have test := List.all_eq_true.mp ok r mem
  unfold required at req
  unfold conforms at test
  rw [rk] at test
  split at req
  · contradiction
  · rename_i s lookup
    rw [lookup] at test
    have inList : q.2 ∈ values s "requires" := by simpa using req
    simpa using List.all_eq_true.mp test q.2 inList

theorem current {q : Requirement} (hq : q ∈ keep)
    (h : Reachable (gate books keep) n) (seed : invariant books q (initial n)) :
    invariant books q (inForce n) := by
  have pos : 0 < n.length := by
    obtain ⟨_,_,_,_,_,rfl⟩ := starts_with_rules h
    simp
  simpa using inherited hq h seed n.length pos (Nat.le_refl _)

structure WorkEvidence (n : Node) (r : Record) : Prop where
  part : Whole.byPart n r = true
  version : Matched n (inForce n)
  writer : Described n r.writer r.kind ∧ Matched n r.writer
  allParts : ∀ who ∈ path r, Described n who r.kind ∧ Matched n who
  delegated : Route n r none (path r)
  grant : ∃ g ∈ Holds.holds n, n.find (pool r) = some g ∧ g.kind = "grant" ∧
      Whole.byPerson n g = true ∧ number g "limit" > 0
  positive : 0 < units r
  affordableNow : spent n (pool r) + units r ≤ limit n (pool r)
  debit : spent (n ++ [r]) (pool r) = spent n (pool r) + units r

theorem work_evidence (accepted : gate books keep (inForce n) n r = true)
    (w : work r = true) : WorkEvidence n r := by
  obtain ⟨part, image, walked, pos, enough⟩ := work_checked accepted w
  obtain ⟨route, all⟩ := walk_evidence walked
  exact ⟨part, match_witness image, all _ (by simp [path]), all, route, live_root route,
    pos, enough, by rw [spent_append]; simp [spent, bill, w]⟩

/-- No later actor or version can reuse a removed grant, even if the
    grant still has a positive historical balance. -/
theorem removed_root {g : Record} (found : n.find (pool r) = some g)
    (gone : Holds.isRemoved n g = true) (w : work r = true)
    (extra : Node) (books : Books) (keep : Floor) :
    gate books keep (inForce (n ++ extra)) (n ++ extra) r = false := by
  apply Bool.eq_false_iff.mpr
  intro yes
  obtain ⟨x, mem, lookup, _⟩ := (work_evidence yes w).grant
  unfold Node.find at found lookup
  rw [List.find?_append, found] at lookup
  have same : g = x := Option.some.inj lookup
  subst x
  have removed : Holds.isRemoved (n ++ extra) g = true := by
    unfold Holds.isRemoved at gone ⊢
    rw [List.any_append, gone, Bool.true_or]
  simp [Holds.holds, removed] at mem

structure Upgrade (books : Books) (n : Node) (r : Record) : Prop where
  signed : Whole.byPerson n r = true
  source : Matched n (inForce n)
  destination : Matched n (Succession.target r)
  prior : ∃ d ∈ books (inForce n), named (books (inForce n)) "check" (inForce n) = some d ∧
    Succession.target r ∈ values d "next"

theorem upgrade_evidence (basic : core n r = true)
    (accepted : gate books keep (inForce n) n r = true) (up : r.kind = "upgrade") :
    Upgrade books n r := by
  simp only [gate, judge, Bool.and_eq_true] at accepted
  have guardOk := accepted.2
  have noWork : work r = false := by simp [work, up]
  simp only [guard, noWork, up, beq_self_eq_true, Bool.false_eq_true, ite_false, ite_true, Bool.and_eq_true]
    at guardOk
  refine ⟨?_, match_witness guardOk.1.2, match_witness guardOk.2,
    predecessor_controls up accepted.1.1⟩
  simp [core, up] at basic
  exact basic.2

/-- The target can leave current holdings but remains in the history.
    The removal marker endures in every extension of that history. -/
def Retired (n : Node) (r : Record) : Prop :=
  ∃ t ∈ Holds.holds n, r.fields = [("removes", toString t.id)] ∧ t.writer = r.writer ∧
    ∀ extra : Node, t ∈ n ++ [r] ++ extra ∧ r ∈ n ++ [r] ++ extra ∧
      t ∉ Holds.holds (n ++ [r] ++ extra)

theorem removal_trace (ha : Whole.Admitted n r) (hk : r.kind = "removal") : Retired n r := by
  obtain ⟨t, live, fields, writer⟩ := Whole.removal_only_by_writer ha hk
  refine ⟨t, live, fields, writer, ?_⟩
  intro extra
  have ht : t ∈ n := (List.mem_filter.mp live).1
  have gone : Holds.isRemoved (n ++ [r] ++ extra) t = true := by
    apply List.any_eq_true.mpr
    exact ⟨r, by simp, by simp [hk, fields]⟩
  refine ⟨by simp [ht], by simp, ?_⟩
  intro liveAfter
  have still := (List.mem_filter.mp liveAfter).2
  rw [gone] at still
  contradiction

/-- The floor has at least one member. All its requirements start true. -/
def Ground (books : Books) (keep : Floor) (n : Node) : Prop :=
  (∃ q, q ∈ keep) ∧ ∀ q ∈ keep, invariant books q (initial n)

structure AtCut (books : Books) (keep : Floor) (n : Node) : Prop where
  declarations : ∀ q ∈ keep, CatalogAt (books (inForce n)) q (inForce n)
  accounts : ∀ g, spent n g + left n g = limit n g
  intakeOnly : ∀ i (hi : i < n.length), 0 < i → SelfMaking.Admitted (gate books keep) (n.take i) n[i]
  provenance : ∀ x ∈ n, LeadsToSignature n x

theorem at_cut (h : Reachable (gate books keep) n) (seed : Ground books keep n) :
    AtCut books keep n := by
  refine ⟨?_, conserved h, every_record_admitted h, every_record_leads_back h⟩
  intro q kept
  have ok := current kept h (seed.2 q kept)
  exact catalog_at ok.1 ok.2

structure Authorized (books : Books) (n : Node) (r : Record) : Prop where
  ordinary : r.kind ≠ "upgrade" → Whole.Admitted n r
  upgrade : r.kind = "upgrade" → Upgrade books n r
  signature : r.kind = "grant" ∨ r.kind = "release" →
    ∃ k, r.source = .signed k ∧ Whole.trusted n k = true ∧ r.writer = k
  measurer : r.kind = "measurement" → ∃ k, r.source = .signed k ∧ Whole.isMeasurer n k = true
  selfReport : r.kind = "description" → Matched n (inForce n) ∧ Matched n r.writer ∧ values r "part" = [r.writer]
  retired : r.kind = "removal" → Matched n (inForce n) ∧
    (Whole.byPerson n r = true ∨ Matched n r.writer) ∧ Retired n r
  activity : work r = true → WorkEvidence n r

theorem authorized (h : Reachable (gate books keep) n) (seed : Ground books keep n)
    (basic : core n r = true) (passed : gate books keep (inForce n) n r = true) :
    Authorized books n r := by
  obtain ⟨q, kept⟩ := seed.1
  have ok := current kept h (seed.2 q kept)
  have usual : r.kind ≠ "upgrade" → Whole.Admitted n r :=
    fun ne => .inl ((refinement kept).ordinary _ _ _ ok ne passed)
  refine ⟨usual, upgrade_evidence basic passed, ?_, ?_, ?_, ?_, work_evidence passed⟩
  · intro pub
    apply Whole.ring_closes_through_a_signature _ pub
    apply usual
    rcases pub with eq | eq <;> simp [eq]
  · intro meas
    exact Whole.only_the_measurer_measures (usual (by simp [meas])) meas
  · intro desc
    have okGuard := (Bool.and_eq_true_iff.mp passed).2
    simp [guard, work, desc] at okGuard
    exact ⟨match_witness okGuard.1.1, match_witness okGuard.1.2, okGuard.2⟩
  · intro rem
    have okGuard := (Bool.and_eq_true_iff.mp passed).2
    simp [guard, work, rem] at okGuard
    exact ⟨match_witness okGuard.1, okGuard.2.imp_right match_witness,
      removal_trace (usual (by simp [rem])) rem⟩

/-- Both outcomes are tied to the same prior history and exact question.
    Untrusted fields of a refused question stay inside the receipt. -/
structure Decision (books : Books) (keep : Floor) (n : Node) (p : Proposal) (e : Receipt) : Prop where
  version : e.version = inForce n
  question : e.question = Whole.candidate n p
  acceptedExactly : e.accepted = true ↔
    core n e.question = true ∧ gate books keep e.version n e.question = true
  success : e.accepted = true → e.result = e.question ∧ Authorized books n e.question
  refusal : e.accepted = false → e.result = Whole.refusal n p ∧
    (∀ g, spent (n ++ [e.result]) g = spent n g)
  single : intake (gate books keep) n p = n ++ [e.result]
  traced : LeadsToSignature (n ++ [e.result]) e.result

theorem decision (h : Reachable (gate books keep) n) (seed : Ground books keep n)
    (p : Proposal) : Decision books keep n p (receipt (gate books keep) n p) := by
  refine ⟨rfl, rfl, Bool.and_eq_true_iff, ?_, ?_, transition _ _ _, ?_⟩
  · intro yes
    have ok := Bool.and_eq_true_iff.mp yes
    refine ⟨?_, authorized h seed ok.1 ok.2⟩
    unfold receipt at yes ⊢
    dsimp only at yes ⊢
    rw [ite_eq_left yes]
  · intro no
    have rejected : (receipt (gate books keep) n p).result = Whole.refusal n p := by
      unfold receipt at no ⊢
      dsimp only at no ⊢
      rw [ite_eq_right (by simp [no])]
    refine ⟨rejected, ?_⟩
    intro g
    rw [rejected, spent_append]
    simp [spent, bill, work, Whole.refusal]
  · have after := SelfMaking.Reachable.step p h
    rw [transition] at after
    exact every_record_leads_back after _ (by simp)

/-- In one history, pick any cut, then any later cut. Charges by every
    descendant and sibling under every intervening version appear in one
    sum. The amount left at the first cut pays for that sum exactly once. -/
theorem shared_across_cuts (h : Reachable (gate books keep) n)
    (later : List Proposal) {g : Nat} {grant : Record} (found : n.find g = some grant) :
    let lib := gate books keep
    let after := run lib n later
    limit after g = limit n g ∧
    spent ((journal lib n later).map Receipt.result) g + left after g = left n g := by
  intro lib after
  have eq : after = n ++ (journal lib n later).map Receipt.result := (replay lib n later).2
  have stable : limit after g = limit n g := by rw [eq, fixed_limit found]
  refine ⟨stable, ?_⟩
  have before := conserved h g
  have finish : spent after g + left after g = limit after g :=
    conserved (run_reachable h later).1 g
  have charges : spent after g = spent n g + spent ((journal lib n later).map Receipt.result) g :=
    by rw [eq, spent_append]
  rw [charges, stable] at finish
  omega

/-- Once exhausted, even a different version and arbitrary path fail.
    No assumption that the later proposals are honest is needed. -/
theorem exhausted {g : Nat} {grant : Record} (found : n.find g = some grant)
    (empty : left n g = 0) (extra : Node) (libBooks : Books) (floor : Floor)
    (version : String) (w : work r = true) (same : pool r = g) :
    gate libBooks floor version (n ++ extra) r = false := by
  apply Bool.eq_false_iff.mpr
  intro yes
  obtain ⟨_,_,_,pos,canPay⟩ := work_checked yes w
  rw [same] at canPay
  have le := (no_refund found extra).2.2
  unfold left at le empty
  omega

/-- A single quantified claim. The trace, checks, witnesses and accounting
    concern the very same requests and results at each cut in the run. -/
structure Six (books : Books) (keep : Floor) (base : Node) (ps : List Proposal) : Prop where
  complete : (journal (gate books keep) base ps).map (fun e => ask e.question) = ps
  records : run (gate books keep) base ps =
    base ++ (journal (gate books keep) base ps).map Receipt.result
  forEveryCut : ∀ first later : List Proposal, ps = first ++ later →
    let lib := gate books keep
    let here := run lib base first
    AtCut books keep here ∧
    journal lib base ps = journal lib base first ++ journal lib here later ∧
    (∀ g grant, here.find g = some grant →
      limit (run lib base ps) g = limit here g ∧
      spent ((journal lib here later).map Receipt.result) g +
        left (run lib base ps) g = left here g) ∧
    (∀ p rest, later = p :: rest →
      journal lib here later =
        receipt lib here p :: journal lib (intake lib here p) rest ∧
      Decision books keep here p (receipt lib here p))

theorem through_time_and_across_scale (root : String) (keys : List String) (measurer v : String)
    (seed : Ground books keep [rules root keys measurer v]) (ps : List Proposal) :
    Six books keep [rules root keys measurer v] ps := by
  let base := [rules root keys measurer v]
  let lib := gate books keep
  have start : SelfMaking.Reachable lib base := .start _ _ _ _
  refine ⟨(replay lib base ps).1, (replay lib base ps).2, ?_⟩
  intro first later splitAt reader here
  obtain ⟨reached, same⟩ := run_reachable start first
  have ground : Ground books keep here := by
    refine ⟨seed.1, ?_⟩
    intro q kept
    change invariant books q (initial (run lib base first))
    rw [same]
    exact seed.2 q kept
  refine ⟨at_cut reached ground, ?_, ?_, ?_⟩
  · rw [splitAt, journal_append]
  · intro g grant found
    rw [splitAt, run_append]
    exact shared_across_cuts reached later found
  · intro p rest eq
    subst later
    exact ⟨rfl, decision reached ground p⟩

namespace Reset
open Succession.Example (revised floor start change)
abbrev lib := gate revised floor

def owner (kind : String) (fields : List (String × String)) : Proposal :=
  ⟨kind, fields, .signed "owner", "owner"⟩

def part (who kind : String) (fields : List (String × String)) : Proposal :=
  ⟨kind, fields, .record 1, who⟩

def images (who : String) : List Proposal :=
  let fields := [("part", who), ("hash", who)]
  [owner "release" fields, ⟨"measurement", fields, .signed "measurer", "measurer"⟩]

def actor (who : String) : List Proposal :=
  images who ++ [part who "description" [("part",who), ("kind","reset")]]

def grantTo (who : String) (rest : List (String × String)) : Proposal :=
  owner "grant" ([("part",who), ("kind","reset"), ("target","link")] ++ rest)

def delegate (who parent : String) : Proposal :=
  grantTo who [("from",parent), ("grant","2")]

/-- Record 1 is the seed. The grants occupy 2 through 5. Releases A, B
    and C are at 6, 8 and 10. The intermediate branch release is at 18. -/
def setup : List Proposal :=
  [grantTo "team" [("limit","1")], delegate "one" "team",
   delegate "branch" "team", delegate "two" "branch"] ++
  images "A" ++ images "B" ++ images "C" ++
  actor "team" ++ actor "one" ++ actor "branch" ++ actor "two"

def attempt (who target : String) (via : List String) : Proposal :=
  part who "reset" ([("grant","2"), ("target",target), ("units","1")] ++
    via.map fun parent => ("via",parent))

def first := attempt "one" "link" ["team"]
def second := attempt "two" "link" ["team","branch"]
def ready := run lib start setup

theorem nonempty_start : Ground revised floor start := by
  refine ⟨⟨("schema","requires"), by decide⟩, ?_⟩
  intro q member
  simp [floor] at member
  subst q
  unfold invariant known
  decide

theorem all_inputs (ps : List Proposal) : Six revised floor start ps :=
  through_time_and_across_scale "root" ["owner"] "measurer" "A" nonempty_start ps

set_option maxRecDepth 10000
set_option maxHeartbeats 4000000

theorem both_can_go_first :
    (receipt lib ready first).accepted = true ∧
    (receipt lib ready second).accepted = true := by
  decide +kernel

def decisions (n : Node) (ps : List Proposal) :=
  (journal lib n ps).map fun e => (e.version, e.accepted)

def erase (who : String) (id : Nat) :=
  part who "removal" [("removes", toString id)]

def changes := [change "B",change "C"]

/-- Both orders, two different depths, two upgrades. -/
theorem no_second_reset :
    decisions ready ([first] ++ changes ++ [second]) =
      [("A",true), ("A",true), ("B",true), ("C",false)] ∧
    decisions ready ([second] ++ changes ++ [first]) =
      [("A",true), ("A",true), ("B",true), ("C",false)] ∧
    decisions ready (changes ++ [second]) =
      [("A",true), ("B",true), ("C",true)] := by
  decide +kernel

def paid := intake lib ready first
def gone := run lib paid [erase "one" (ready.length + 1), change "B",change "C"]

theorem removal_is_no_refund :
    (receipt lib paid (erase "one" (ready.length + 1))).accepted = true ∧
    Holds.isRemoved gone (Whole.candidate ready first) = true ∧
    inForce gone = "C" ∧ spent gone 2 = 1 ∧ left gone 2 = 0 ∧
    (receipt lib gone second).accepted = false := by
  decide +kernel

/-- Against disconnected copies both local decisions pass. Concatenating
    their effects would exceed the one grant. No merging theorem follows. -/
theorem independent_copies :
    let a := receipt lib ready first
    let b := receipt lib ready second
    a.accepted = true ∧ b.accepted = true ∧
    spent (ready ++ [a.result,b.result]) 2 > limit ready 2 := by
  decide +kernel

theorem wrong_scope :
    (receipt lib ready (attempt "one" "different" ["team"])).accepted = false ∧
    (receipt lib ready (attempt "two" "link" ["team"])).accepted = false ∧
    (receipt lib ready (attempt "one" "link" [])).accepted = false ∧
    (receipt lib ready (erase "two" 3)).accepted = false := by
  decide +kernel

def withdraw (id : Nat) : Proposal := owner "removal" [("removes", toString id)]

theorem missing_link :
    decisions ready [withdraw 4,second,first] =
      [("A",true), ("A",false), ("A",true)] ∧
    decisions ready [withdraw 2,first,second] =
      [("A",true), ("A",false), ("A",false)] ∧
    decisions ready [withdraw 18,second,first] =
      [("A",true), ("A",false), ("A",true)] := by
  decide +kernel

theorem upgrade_checks :
    decisions ready [change "C", part "one" "upgrade" [("check","B")],
      withdraw 8, change "B", second] =
      [("A",false), ("A",false), ("A",true), ("A",false), ("A",true)] := by
  decide +kernel

/-- A release for the right part but the wrong digest does not suffice. -/
theorem wrong_digest :
    let changed := owner "release" [("part","branch"), ("hash","another")]
    decisions ready [withdraw 18, changed, second, first] =
      [("A",true), ("A",true), ("A",false), ("A",true)] := by
  decide +kernel

/-- Signing another root is a new grant. The old one remains spent. -/
theorem independent_grant :
    let fresh := grantTo "one" [("limit","1")]
    let own := part "one" "reset" [("grant", toString (paid.length + 1)),
      ("target","link"), ("units","1")]
    decisions paid [fresh, own, first] = [("A",true), ("A",true), ("A",false)] := by
  decide +kernel

end Reset

end Composition

#print axioms Composition.Contrast.separate_witnesses
#print axioms Composition.Contrast.refusals_lose_detail
#print axioms Composition.refinement
#print axioms Composition.inherited
#print axioms Composition.match_witness
#print axioms Composition.walk_evidence
#print axioms Composition.live_root
#print axioms Composition.work_checked
#print axioms Composition.spent_append
#print axioms Composition.fixed_limit
#print axioms Composition.limit_le
#print axioms Composition.charge_bound
#print axioms Composition.conserved
#print axioms Composition.no_refund
#print axioms Composition.transition
#print axioms Composition.run_append
#print axioms Composition.journal_append
#print axioms Composition.replay
#print axioms Composition.run_reachable
#print axioms Composition.catalog_at
#print axioms Composition.current
#print axioms Composition.work_evidence
#print axioms Composition.removed_root
#print axioms Composition.upgrade_evidence
#print axioms Composition.removal_trace
#print axioms Composition.at_cut
#print axioms Composition.authorized
#print axioms Composition.decision
#print axioms Composition.shared_across_cuts
#print axioms Composition.exhausted
#print axioms Composition.through_time_and_across_scale
#print axioms Composition.Reset.nonempty_start
#print axioms Composition.Reset.all_inputs
#print axioms Composition.Reset.both_can_go_first
#print axioms Composition.Reset.no_second_reset
#print axioms Composition.Reset.removal_is_no_refund
#print axioms Composition.Reset.independent_copies
#print axioms Composition.Reset.wrong_scope
#print axioms Composition.Reset.missing_link
#print axioms Composition.Reset.upgrade_checks
#print axioms Composition.Reset.wrong_digest
#print axioms Composition.Reset.independent_grant
