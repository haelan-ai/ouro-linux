-- SPDX-License-Identifier: MPL-2.0

import SelfMaking

/- Governing the successor. This is a host proof over the Ring model.
   A signature here is the existing Source.signed constructor. -/
namespace Succession
open SelfMaking

/-- The name that the original reader would take from an upgrade. -/
def target (r : Record) := (r.fields.lookup "check").getD ""

/-- The current version can impose any additional restrictions. The first
    obligation is local to one transition. The second concerns ordinary
    admissions. Neither assumes that an entire history is already safe. -/
structure Obligations (library : String → Check) (valid : String → Prop) : Prop where
  successor : ∀ v n r, valid v → r.kind = "upgrade" →
    library v n r = true → valid (target r)
  ordinary : ∀ v n r, valid v → r.kind ≠ "upgrade" →
    library v n r = true → Whole.check n r = true

variable {lib : String → Check} {valid : String → Prop} {node : Node}

/-- Every nonempty prefix retains the invariant. Changes of name use the
    already proved rule that a trusted signer and the previous check
    admitted this upgrade. Staying on a version needs no new assumption. -/
theorem every_prefix (law : Obligations lib valid)
    (h : Reachable lib node) (seed : valid (initial node))
    (i : Nat) (pos : 0 < i) (bound : i ≤ node.length) :
    valid (inForce (node.take i)) := by
  induction i with
  | zero => omega
  | succ i ih =>
    by_cases first : i = 0
    · subst i
      obtain ⟨root, keys, measurer, check, rest, rfl⟩ := starts_with_rules h
      simpa [inForce, initial, Whole.rulesField, Node.find, rules, Whole.rules] using seed
    have prev := ih (by omega) (by omega)
    by_cases same : inForce (node.take (i + 1)) = inForce (node.take i)
    · rw [same]
      exact prev
    have hi : i < node.length := by omega
    obtain ⟨upgrade, _, accepted⟩ :=
      check_changes_only_by_signed_upgrade h i hi (by omega) same
    have newid : inForce (node.take (i + 1)) = target node[i] := by
      rw [← List.take_append_getElem hi]
      unfold inForce
      rw [List.reverse_append, List.reverse_singleton, List.singleton_append, List.find?_cons]
      simp [upgrade, target]
    rw [newid]
    exact law.successor _ _ _ prev upgrade accepted

/-- Transfer ordinary records, including the intake's refusals, back to the
    fixed Ring's existing admission theorems. Upgrades have their own rule. -/
theorem ordinary_history (law : Obligations lib valid)
    (h : Reachable lib node) (seed : valid (initial node))
    (i : Nat) (hi : i < node.length) (pos : 0 < i)
    (ordinary : node[i].kind ≠ "upgrade") :
    Whole.Admitted (node.take i) node[i] := by
  rcases every_record_admitted h i hi pos with ⟨_, checked⟩ | refused
  · exact .inl (law.ordinary _ _ _ (every_prefix law h seed i pos (by omega))
      ordinary checked)
  · exact .inr refused

/-- A concrete consequence across arbitrarily many changes of check. -/
theorem grants_and_releases (law : Obligations lib valid)
    (h : Reachable lib node) (seed : valid (initial node))
    (i : Nat) (hi : i < node.length) (pos : 0 < i)
    (person : node[i].kind = "grant" ∨ node[i].kind = "release") :
    ∃ k, node[i].source = .signed k ∧ Whole.trusted (node.take i) k = true ∧
      node[i].writer = k := by
  have ordinary : node[i].kind ≠ "upgrade" := by
    rcases person with hk | hk <;> simp [hk]
  exact Whole.ring_closes_through_a_signature
    (ordinary_history law h seed i hi pos ordinary) person

/- Test the claim without the obligations. This uses the original intake.
   The two library entries below are hypothetical mathematical functions. -/
namespace Example

def start : Node := [rules "root" ["owner"] "measurer" "A"]

def change (next : String) : Proposal :=
  { kind := "upgrade", fields := [("check", next)],
    source := .signed "owner", writer := "owner" }

def request : Proposal :=
  { kind := "grant", fields := [("part", "worker"), ("kind", "sample")],
    source := .record 1, writer := "worker" }

def loose : String → Check
  | "A" => checks "v1"
  | "B" => fun _ _ => true
  | _ => fun _ _ => false

def after := intake loose start (change "B")
def later := intake loose after request

/-- Even a trusted, correctly admitted change does not by itself entail
    that the next check preserves the requirement on grants. -/
theorem signature_alone_is_insufficient :
    Reachable loose later ∧
    Whole.byPerson start (Whole.candidate start (change "B")) = true ∧
    loose (inForce start) start (Whole.candidate start (change "B")) = true ∧
    inForce after = "B" ∧
    Whole.check after (Whole.candidate after request) = false ∧
    later = after ++ [Whole.candidate after request] ∧
    (Whole.candidate after request).source = .record 1 := by
  refine ⟨.step request (.step (change "B") (.start _ _ _ _)), ?_⟩
  decide

end Example

/- A finite example of description. The records themselves name the fields
   required on records of each kind. The meaning of "requires", first
   reader, fixed intake, and authentic binding of this book to a release
   are external. Field presence is the only schema language tested here. -/
namespace Catalog

def values (r : Record) (field : String) : List String :=
  (r.fields.filter (fun p => p.1 == field)).map Prod.snd

def named (book : Node) (kind name : String) : Option Record :=
  match book.filter (fun d => d.kind == kind && values d "name" == [name]) with
  | [d] => some d
  | _ => none

theorem named_in_book {book : Node} {k name : String} {d : Record}
    (h : named book k name = some d) :
    d ∈ book ∧ d.kind = k ∧ values d "name" = [name] := by
  unfold named at h
  split at h
  · rename_i r eq
    cases h
    have mem : d ∈ book.filter (fun x => x.kind == k && values x "name" == [name]) :=
      by rw [eq]; simp
    simpa using (List.mem_filter.mp mem)
  · contradiction

def conforms (book : Node) (r : Record) : Bool :=
  match named book "schema" r.kind with
  | none => false
  | some s => (values s "requires").all fun f => !(values r f).isEmpty

def closed (book : Node) : Bool := book.all (conforms book)

/-- The schema for schemas goes through the same lookup and field tests.
    Closure of these references does not certify the contents as trusted. -/
theorem schema_describes_itself {book : Node} (ok : closed book = true)
    {r : Record} (present : r ∈ book) :
    ∃ s ∈ book, named book "schema" s.kind = some s ∧ s.kind = "schema" ∧
      conforms book s = true := by
  have all := List.all_eq_true.mp ok
  have first := all r present
  unfold conforms at first
  split at first
  · contradiction
  · rename_i d hd
    obtain ⟨member, kind, _⟩ := named_in_book hd
    have second := all d member
    unfold conforms at second
    rw [kind] at second
    split at second
    · contradiction
    · rename_i s hs
      obtain ⟨mem, ks, _⟩ := named_in_book hs
      exact ⟨s, mem, by rw [ks]; exact hs, ks, all s mem⟩

/-- At a given version, the old check names the successors it will
    consider. A candidate may be looked up, but its own choices have
    no vote on this transition. The existing core checks the signer. -/
def reader (book : Node) (v : String) : Check := fun n r =>
  match named book "check" v with
  | none => false
  | some current =>
    if r.kind = "upgrade" then
      closed book && (values r "check" == [target r]) &&
      (values current "next").contains (target r) &&
      (named book "check" (target r)).isSome
    else
      Whole.check n r && !(values current "deny").contains r.kind

def known (book : Node) (v : String) : Prop :=
  closed book = true ∧ (named book "check" v).isSome = true

/-- Every book interpreted in this way meets the two obligations.
    The starting version must still be independently grounded. -/
theorem obligations (book : Node) : Obligations (reader book) (known book) := by
  constructor
  · intro v n r _ up h
    unfold reader at h
    split at h
    · contradiction
    · rw [ite_eq_left up] at h
      simp only [Bool.and_eq_true] at h
      exact ⟨h.1.1.1, h.2⟩
  · intro v n r _ ordinary h
    unfold reader at h
    split at h
    · contradiction
    · rw [ite_eq_right ordinary] at h
      simp only [Bool.and_eq_true] at h
      exact h.1

/-- A new version cannot put its own name on the old version's list. -/
theorem predecessor_controls {book : Node} {v : String} {n : Node} {r : Record}
    (up : r.kind = "upgrade") (accepted : reader book v n r = true) :
    ∃ current ∈ book, named book "check" v = some current ∧
      target r ∈ values current "next" := by
  unfold reader at accepted
  split at accepted
  · contradiction
  · rename_i current hc
    rw [ite_eq_left up] at accepted
    simp only [Bool.and_eq_true, List.contains_iff_mem] at accepted
    exact ⟨current, (named_in_book hc).1, hc, accepted.1.2⟩

/-- Every prefix has a check declaration and a schema for schemas.
    This holds through changes, ordinary records and refusals. -/
theorem every_version_described {book : Node}
    (h : Reachable (reader book) node) (seed : known book (initial node))
    (i : Nat) (pos : 0 < i) (bound : i ≤ node.length) :
    (∃ d ∈ book, named book "check" (inForce (node.take i)) = some d ∧
      conforms book d = true) ∧
    (∃ s ∈ book, named book "schema" s.kind = some s ∧ s.kind = "schema" ∧
      conforms book s = true) := by
  obtain ⟨ok, registered⟩ := every_prefix (obligations book) h seed i pos bound
  obtain ⟨d, found⟩ := Option.isSome_iff_exists.mp registered
  have mem := (named_in_book found).1
  exact ⟨⟨d, mem, found, List.all_eq_true.mp ok d mem⟩, schema_describes_itself ok mem⟩

end Catalog

namespace Example
open Catalog

/-- Finite catalog in the same Record format. The labels on its sources
    are illustrative data. Authenticating the catalog is outside the model. -/
def entry (id : Nat) (kind : String) (fields : List (String × String)) : Record :=
  { id, kind, fields, source := .signed "owner", writer := "owner" }

def book : Node := [
  entry 1 "schema" [("name", "schema"), ("requires", "name"), ("requires", "requires")],
  entry 2 "schema" [("name", "check"), ("requires", "name"), ("requires", "next")],
  entry 3 "check" [("name", "A"), ("next", "B")],
  entry 4 "check" [("name", "B"), ("next", "C"), ("deny", "grant")],
  entry 5 "check" [("name", "C"), ("next", "C")] ]

abbrev readBook := reader book
def onB := intake readBook start (change "B")
def onC := intake readBook onB (change "C")
def signedGrant : Proposal := { request with source := .signed "owner", writer := "owner" }

/-- A nonvacuous example. Changing policy changes what a signed person
    can request. Both changes are real transitions under the old intake. -/
theorem two_changes :
    Reachable readBook onC ∧ known book (initial onC) ∧
    inForce start = "A" ∧ inForce onB = "B" ∧ inForce onC = "C" ∧
    intake readBook start signedGrant = start ++ [Whole.candidate start signedGrant] ∧
    intake readBook onB signedGrant = onB ++ [Whole.refusal onB signedGrant] ∧
    intake readBook onC request = onC ++ [Whole.refusal onC request] := by
  refine ⟨.step (change "C") (.step (change "B") (.start _ _ _ _)), ?_⟩
  unfold known
  decide

/-- C would accept the change. A rejects the jump, even with a signature.
    The refusal is appended. It does not change the active version. -/
theorem cannot_skip :
    Whole.byPerson start (Whole.candidate start (change "C")) = true ∧
    readBook "C" start (Whole.candidate start (change "C")) = true ∧
    intake readBook start (change "C") = start ++ [Whole.refusal start (change "C")] ∧
    inForce (intake readBook start (change "C")) = "A" := by
  decide

/-- Even an explicitly allowed transition cannot use a past record as
    its signature. -/
theorem cannot_substitute_a_trace :
    let p : Proposal := { change "B" with source := .record 1 }
    readBook "A" start (Whole.candidate start p) = true ∧
    intake readBook start p = start ++ [Whole.refusal start p] := by
  decide

/-- The failed prediction was that the incomplete declaration would
    reject itself. Deleting the requirement also deletes its own test. -/
def omitted : Node := entry 1 "schema" [("name", "schema")] :: book.tail

theorem self_check_is_insufficient :
    closed book = true ∧ closed omitted = true ∧
    conforms book (entry 1 "schema" [("name", "schema")]) = false := by
  decide

end Example

/- One possible preservation law when the catalog itself changes.
   An externally chosen set of obligations names the field requirements
   we want to study. It is independent of any candidate declaration. -/
namespace Revision
open Catalog

abbrev Requirement := String × String

def required (book : Node) (q : Requirement) : Bool :=
  match named book "schema" q.1 with
  | none => false
  | some s => (values s "requires").contains q.2

def retains (protectedFields : List Requirement) (old new : Node) : Bool :=
  protectedFields.all fun q => !(required old q) || required new q

/-- A fixed lookup binds a version to one exact catalog. The old reader
    judges the proposal, the new catalog must describe the target, and
    the transition must preserve the designated requirements. -/
def judge (books : String → Node) (keep : List Requirement) (v : String) : Check :=
  fun n r =>
    reader (books v) v n r &&
    (if r.kind = "upgrade" then
       let next := books (target r)
       closed next && (named next "check" (target r)).isSome &&
       retains keep (books v) next
     else true)

def invariant (books : String → Node) (q : Requirement) (v : String) : Prop :=
  known (books v) v ∧ required (books v) q = true

theorem obligations (books : String → Node) {keep : List Requirement}
    {q : Requirement} (protectedField : q ∈ keep) :
    Obligations (judge books keep) (invariant books q) := by
  constructor
  · intro v n r prior up accepted
    unfold judge at accepted
    rw [ite_eq_left up] at accepted
    simp only [Bool.and_eq_true] at accepted
    refine ⟨accepted.2.1, ?_⟩
    have kept := List.all_eq_true.mp accepted.2.2 q protectedField
    simpa [prior.2] using kept
  · intro v n r prior ordinary accepted
    unfold judge at accepted
    simp only [Bool.and_eq_true] at accepted
    exact (Catalog.obligations (books v)).ordinary v n r prior.1 ordinary accepted.1

/-- A protected requirement present at the root remains in force. Every
    declaration of the relevant kind in the current catalog actually carries
    the field. The schema itself can be that kind. -/
theorem across_revisions {books : String → Node} {keep : List Requirement}
    {q : Requirement} (kept : q ∈ keep) (h : Reachable (judge books keep) node)
    (seed : invariant books q (initial node))
    (i : Nat) (pos : 0 < i) (bound : i ≤ node.length) :
    let current := books (inForce (node.take i))
    required current q = true ∧
    (∀ r ∈ current, r.kind = q.1 → (values r q.2).isEmpty = false) ∧
    (∃ s ∈ current, named current "schema" s.kind = some s ∧
      s.kind = "schema" ∧ conforms current s = true) := by
  intro current
  obtain ⟨⟨ok, existsCheck⟩, req⟩ := every_prefix (obligations books kept) h seed i pos bound
  obtain ⟨check, found⟩ := Option.isSome_iff_exists.mp existsCheck
  refine ⟨req, ?_, schema_describes_itself ok (named_in_book found).1⟩
  intro r mem rk
  have test := List.all_eq_true.mp ok r mem
  change required current q = true at req
  unfold required at req
  unfold conforms at test
  rw [rk] at test
  split at req
  · contradiction
  · rename_i s lookup
    rw [lookup] at test
    have inList : q.2 ∈ values s "requires" := by simpa using req
    have present := List.all_eq_true.mp test q.2 inList
    simpa using present

end Revision

namespace Example
open Catalog Revision

/-- Same policy and signature in both comparisons. A valid old check
    accepts the transition, but the proposed catalog lost a requirement. -/
def weakened (v : String) : Node := if v = "B" then omitted else book
def floor : List Requirement := [("schema", "requires")]

theorem omission_is_refused :
    reader book "A" start (Whole.candidate start (change "B")) = true ∧
    intake (judge weakened []) start (change "B") = onB ∧
    intake (judge weakened floor) start (change "B") =
      start ++ [Whole.refusal start (change "B")] := by
  decide

/-- A genuine change to the schema is still possible. B and C additionally
    require a tag on every check, and the records supply it. -/
def stronger : Node := [
  entry 1 "schema" [("name", "schema"), ("requires", "name"), ("requires", "requires")],
  entry 2 "schema" [("name", "check"), ("requires", "name"), ("requires", "next"),
                    ("requires", "tag")],
  entry 3 "check" [("name", "A"), ("next", "B"), ("tag", "first")],
  entry 4 "check" [("name", "B"), ("next", "C"), ("tag", "second"), ("deny", "grant")],
  entry 5 "check" [("name", "C"), ("next", "C"), ("tag", "third")] ]

def revised (v : String) : Node := if v = "A" then book else stronger
def last := intake (judge revised floor)
  (intake (judge revised floor) start (change "B")) (change "C")

theorem changes_are_possible :
    Reachable (judge revised floor) last ∧
    invariant revised ("schema", "requires") (initial last) ∧
    required (revised (initial last)) ("check", "tag") = false ∧
    inForce last = "C" ∧
    required (revised (inForce last)) ("check", "tag") = true ∧
    intake (judge revised floor) last request = last ++ [Whole.refusal last request] := by
  refine ⟨.step (change "C") (.step (change "B") (.start _ _ _ _)), ?_⟩
  unfold invariant known
  decide

end Example
end Succession

#print axioms Succession.every_prefix
#print axioms Succession.ordinary_history
#print axioms Succession.grants_and_releases
#print axioms Succession.Example.signature_alone_is_insufficient
#print axioms Succession.Catalog.named_in_book
#print axioms Succession.Catalog.schema_describes_itself
#print axioms Succession.Catalog.obligations
#print axioms Succession.Catalog.predecessor_controls
#print axioms Succession.Catalog.every_version_described
#print axioms Succession.Example.two_changes
#print axioms Succession.Example.cannot_skip
#print axioms Succession.Example.cannot_substitute_a_trace
#print axioms Succession.Example.self_check_is_insufficient
#print axioms Succession.Revision.obligations
#print axioms Succession.Revision.across_revisions
#print axioms Succession.Example.omission_is_refused
#print axioms Succession.Example.changes_are_possible
