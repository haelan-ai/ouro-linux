-- SPDX-License-Identifier: MPL-2.0

/- Each key denotes an entire address, including its version, facet and
   ID. The contract is the publication kept with a trusted row, less the
   words that say only how a client shows it. Names and contracts are
   independent. This models new snapshots only. -/
namespace Continuity

structure Evidence where
  key : Nat
  contract : Nat
  value : Nat
  deriving DecidableEq

structure Claim where
  key : Nat
  contract : Nat
  persistent : Bool
  valid : Bool

def agrees (e : Evidence) (c : Claim) : Prop :=
  e.key = c.key ∧ e.contract = c.contract ∧ c.persistent = true ∧ c.valid = true

instance (e : Evidence) (c : Claim) : Decidable (agrees e c) := by
  unfold agrees
  infer_instance

def restore (e : Evidence) (c : Claim) (live : Option Nat) : Option Nat :=
  live.or (if agrees e c then some e.value else none)

theorem admissible (e : Evidence) (c : Claim) (value : Nat) :
    restore e c none = some value ↔ agrees e c ∧ e.value = value := by
  by_cases h : agrees e c <;> simp [restore, h]

theorem newer (e : Evidence) (c : Claim) (v : Nat) :
    restore e c (some v) = some v := by simp [restore]

theorem neverRelabel {e : Evidence} {c : Claim} (changed : c.contract ≠ e.contract) :
    restore e c none = none := by
  simp [restore, agrees, Ne.symm changed]

-- Once a row is present, replaying any number of boot offers, even
-- under other contracts, cannot replace it. Fresh writes are separate.
def replay (live : Option Nat) : List (Evidence × Claim) → Option Nat
  | [] => live
  | (e, c) :: rest => replay (restore e c live) rest

theorem keepsLive (v : Nat) (offers : List (Evidence × Claim)) :
    replay (some v) offers = some v := by
  induction offers with
  | nil => rfl
  | cons pair _ ih => rcases pair with ⟨e, c⟩; simpa [replay, newer] using ih

theorem trace (offers : List (Evidence × Claim)) (v : Nat)
    (h : replay none offers = some v) :
    ∃ e c, (e, c) ∈ offers ∧ agrees e c ∧ e.value = v := by
  induction offers with
  | nil => simp [replay] at h
  | cons pair rest ih =>
    rcases pair with ⟨e, c⟩
    simp only [replay] at h
    cases selected : restore e c none with
    | none =>
      rw [selected] at h
      obtain ⟨a, b, mem, ok⟩ := ih h
      exact ⟨a, b, List.mem_cons_of_mem _ mem, ok⟩
    | some w =>
      rw [selected, keepsLive] at h
      exact ⟨e, c, List.mem_cons_self, (admissible e c v).mp (selected.trans h)⟩

-- A declaration is charged once per collection. Any eviction decision
-- may drop rows. The surviving rows still require exactly their own
-- declarations. A group number denotes one immutable publication.
def retain (keep : Evidence → Bool) (rows : List Evidence) :=
  (rows.filter keep).map Evidence.contract

theorem coverage (keep : Evidence → Bool) (rows : List Evidence) (k : Nat) :
    k ∈ retain keep rows ↔ ∃ e ∈ rows, keep e = true ∧ e.contract = k := by
  simp only [retain, List.mem_map, List.mem_filter]
  constructor
  · exact fun ⟨e, ⟨m,h⟩, eq⟩ => ⟨e,m,h,eq⟩
  · exact fun ⟨e,m,h,eq⟩ => ⟨e,⟨m,h⟩,eq⟩

/- A link has two readers. Recovery needs the author's exact declaration.
   Navigation also needs to know what an unmarked link means. The context
   stands for the rest of a checked field, including its full path. Only
   readable links enter the model. -/
namespace Navigation

inductive Role where
  | reference | cause | member | change
  deriving DecidableEq

structure Context where
  observation : Bool
  topLevel : Bool
  source : Bool
  rest : Nat

abbrev Field := Context × Option Role

inductive Origin where
  | declared (role : Role)
  | inferred (role : Role)

def explain (f : Field) : Context × Origin :=
  (f.1, match f.2 with
    | some r => .declared r
    | none => .inferred (if f.1.observation && f.1.topLevel && f.1.source
                         then .cause else .reference))

theorem inferredCause (f : Field) :
    (explain f).2 = .inferred .cause ↔
    f.2 = none ∧ f.1.observation ∧ f.1.topLevel ∧ f.1.source := by
  rcases f with ⟨ctx, _ | role⟩
  · simp [explain, Bool.and_eq_true, and_assoc]
  · simp [explain]

def authored (entry : Context × Origin) : Field :=
  (entry.1, match entry.2 with
    | .declared r => some r
    | .inferred _ => none)

theorem preservesFields (fields : List Field) :
    (fields.map explain).map authored = fields := by
  induction fields with
  | nil => rfl
  | cons f fs ih =>
    rcases f with ⟨ctx, _ | role⟩ <;> simp [ih, authored, explain]

-- For any way of identifying a declaration, even a byte-exact comparison,
-- deriving roles preserves refusals as well as successful restorations.
theorem sameRecovery (identify : List Field → Nat) (fields : List Field)
    (saved : Evidence) (writer : Claim) (live : Option Nat) :
    restore saved { writer with contract := identify ((fields.map explain).map authored) } live =
    restore saved { writer with contract := identify fields } live := by
  rw [preservesFields]

-- Two distinct publications of a valid persistent row at the same key.
-- Recording the inference as an explicit role changes the decision.
def publication : Option Role → Nat
  | none => 1
  | some .cause => 3
  | some _ => 4

theorem writingCauseLosesRow (v : Nat) :
    let saved : Evidence := ⟨1, publication none, v⟩
    let claim := fun role => Claim.mk 1 (publication role) true true
    restore saved (claim none) none = some v ∧
    restore saved (claim (some .cause)) none = none := by
  simp [restore, agrees, publication]

end Navigation

namespace Handoff

/- One retained change. The row includes the complete request key and
   result. A frame is the expected checkpoint for this exact change. The
   durable index is read independently. History is the only receipt writer.
   We assume successful disk sync, faithful readback, authentic records
   and an unchanged snapshot between the check and the simulated cut. -/
structure Cut where
  row : Option Evidence
  frame : Option Nat
  index : Option Nat
  aside : Bool

def confirmed (c : Cut) : Bool :=
  !c.aside && c.index.isSome && c.frame == c.index

-- At a power cut the ordinary shutdown flush may never happen. Recovery
-- can use the saved row if the matching frame survived at the checkpoint.
def afterCut (c : Cut) (writer : Claim) : Option Nat := do
  let index ← c.index
  if c.aside || c.frame != some index then none else
    restore (← c.row) writer none

def receipt (c : Cut) : Option Evidence :=
  if confirmed c then c.row else none

theorem backed (c : Cut) (row : Evidence) (h : receipt c = some row) :
    c.row = some row ∧ c.aside = false ∧ ∃ n, c.frame = some n ∧ c.index = some n := by
  unfold receipt at h
  split at h
  · rename_i ok
    simp [confirmed, Bool.and_eq_true] at ok
    obtain ⟨⟨clear, present⟩, equal⟩ := ok
    refine ⟨h, clear, ?_⟩
    cases he : c.index with
    | none => simp [he] at present
    | some n => exact ⟨n, equal.trans he, rfl⟩
  · contradiction

theorem survivesCut (c : Cut) (row : Evidence) (writer : Claim)
    (h : receipt c = some row) (accept : agrees row writer) :
    afterCut c writer = some row.value := by
  obtain ⟨stored, clear, n, frame, index⟩ := backed c row h
  simp [afterCut, stored, clear, frame, index, restore, accept]

-- A timer can expire with a complete disk write and an older TPM index.
theorem diskAlone (r : Evidence) (w : Claim) :
    let c : Cut := ⟨some r, some 56, some 46, false⟩
    c.row = some r ∧ receipt c = none ∧ afterCut c w = none := by
  simp [receipt, confirmed, afterCut]

-- The key and value identify this boot, operation, attempt and live
-- revision. Equality abstracts the address and digest checks in Rust.
-- "admitted" means that any required application has been observed.
-- "ended" means a deadline expired or the observer reported a failure.
inductive Operation where
  | power | firmware | rollback
  deriving DecidableEq

inductive Decision where
  | waiting | refused | checkpointed | volatilePower | unconfirmedRollback

def decide (op : Operation) (expected : Evidence) (live : Option Evidence)
    (c : Cut) (admitted noPartition ended : Bool) : Decision :=
  if ended = false ∧ admitted = true ∧ live = some expected ∧ receipt c = some expected then
    .checkpointed
  else if ended = false ∧ op = .power ∧ admitted = true ∧ live = some expected ∧ noPartition = true then
    .volatilePower
  else if ended then
    if op = .rollback then .unconfirmedRollback else .refused
  else .waiting

-- The decision remains tied to the live revision and the durable index
-- even if the deadline changes or the operation has a fallback policy.
theorem checkpointRequiresEvidence (op : Operation) (e : Evidence)
    (live : Option Evidence) (c : Cut) (admitted noPartition ended : Bool)
    (h : decide op e live c admitted noPartition ended = .checkpointed) :
    ended = false ∧ admitted = true ∧ live = some e ∧ c.row = some e ∧ c.aside = false ∧
      ∃ n, c.frame = some n ∧ c.index = some n := by
  unfold decide at h
  split at h
  · rename_i yes
    exact ⟨yes.1, yes.2.1, yes.2.2.1, backed c e yes.2.2.2⟩
  · split at h
    · contradiction
    · cases ended <;> cases op <;> simp at h

-- Even a complete receipt observed too late cannot reopen the decision.
theorem timeoutWithoutReceipt (e : Evidence) (live : Option Evidence)
    (c : Cut) (admitted : Bool) :
    decide .power e live c admitted false true = .refused ∧
    decide .firmware e live c admitted false true = .refused ∧
    decide .rollback e live c admitted false true = .unconfirmedRollback := by
  simp [decide]

theorem volatileRequiresAdmission (e : Evidence) (live : Option Evidence)
    (c : Cut) (admitted noPartition ended : Bool)
    (h : decide .power e live c admitted noPartition ended = .volatilePower) :
    admitted = true ∧ live = some e ∧ noPartition = true := by
  unfold decide at h
  split at h
  · contradiction
  · split at h
    · rename_i yes
      exact yes.2.2
    · cases ended <;> simp at h

end Handoff

namespace Upgrade

/- The parser supplies a unique name for each field. A field's contract
   includes its type, protection and links. Only plain text facts omit
   explanatory prose from that comparison. Publication identifies the
   full declaration including prose. Display is every word that says only
   how a client shows a row. Reader permissions are separate. -/
structure Field where
  name : Nat
  contract : Nat
  optionalText : Bool
  deriving DecidableEq, BEq

structure Schema where
  publication : Nat
  policy : Nat
  prose : Nat
  display : Nat
  fields : List Field
  deriving DecidableEq, BEq

def known (old : Schema) (f : Field) : Bool :=
  old.fields.any fun g => g.name == f.name

-- What is compared when the writer names no earlier declaration.
def compared (s : Schema) : Schema := { s with publication := 0, display := 0 }

def compatible (old next : Schema) (readers : List Nat) : Bool :=
  decide (compared old = compared next) ||
    (readers.contains old.publication && decide (old.policy = next.policy) &&
      decide (next.fields.filter (known old) = old.fields) &&
      next.fields.all (fun f => known old f || f.optionalText))

-- After retiring the explicit readers, this path accepts only the
-- current publication, whatever either says of how a client shows a row.
-- The separate mask-tightening rule is outside this model.
theorem exactWithoutReaders (old next : Schema) :
    compatible old next [] = true ↔ compared old = compared next := by
  simp [compatible]

-- A writer may change how its kept rows are shown. That alone neither
-- withholds a row from it nor lets it have one.
theorem displayDecidesNothing (old next : Schema) (readers : List Nat) (publication display : Nat) :
    compatible old { next with publication, display } readers = compatible old next readers := by
  simp [compatible, compared]

theorem explicitApproval {old next : Schema} {readers : List Nat}
    (changed : compared old ≠ compared next) (ok : compatible old next readers = true) :
    old.publication ∈ readers ∧ old.policy = next.policy ∧
    next.fields.filter (known old) = old.fields ∧
    ∀ f ∈ next.fields, known old f = false → f.optionalText = true := by
  simp [compatible, changed, List.all_eq_true] at ok
  refine ⟨ok.1.1.1, ok.1.1.2, ok.1.2, ?_⟩
  intro f mem unknown
  simpa [unknown] using ok.2 f mem

theorem preserved {old next : Schema} {readers : List Nat}
    (ok : compatible old next readers = true) (f : Field) (mem : f ∈ old.fields) :
    f ∈ next.fields := by
  by_cases same : compared old = compared next
  · have fields := congrArg Schema.fields same
    exact (show old.fields = next.fields from fields) ▸ mem
  · rw [← (explicitApproval same ok).2.2.1] at mem
    exact (List.mem_filter.mp mem).1

-- A checkpoint carries the durable contract and the exact original
-- bytes. A future writer need not carry this writer's reader list.
def checkpoint (old next : Schema) (readers : List Nat) (valid : Bool)
    (bytes : List UInt8) : Option (Schema × List UInt8) :=
  if compatible old next readers && valid then some (next, bytes) else none

theorem removable {old next saved : Schema} {readers : List Nat} {valid : Bool}
    {before after : List UInt8}
    (h : checkpoint old next readers valid before = some (saved, after)) :
    after = before ∧ saved = next ∧ checkpoint saved next [] valid after = some (next, before) := by
  unfold checkpoint at h
  split at h
  · rename_i ok
    simp at h
    obtain ⟨rfl, rfl⟩ := h
    simp [checkpoint, compatible, (Bool.and_eq_true _ _).mp ok |>.2]
  · contradiction

-- A missing report cannot stand in for an authenticated empty set.
-- Outstanding claims count as unfinished even before a refusal.
def confirmed (submitted refused : Bool) (finished : List Bool) : Bool :=
  submitted && !refused && finished.all id

def commit (trial running stable submitted refused : Bool) (finished : List Bool) : Bool :=
  trial && running && stable && confirmed submitted refused finished

theorem required {trial running stable submitted refused : Bool} {finished : List Bool}
    (h : commit trial running stable submitted refused finished = true) :
    submitted = true ∧ refused = false ∧ ∀ c ∈ finished, c = true := by
  simp [commit, confirmed, List.all_eq_true] at h
  refine ⟨h.2.1.1, h.2.1.2, ?_⟩
  intro c mem
  cases c
  · exact (h.2.2 mem).elim
  · rfl

theorem noTimer (trial running stable : Bool) (finished : List Bool) :
    commit trial running stable false false finished = false ∧
    commit trial running stable true true finished = false ∧
    commit trial running stable true false (false :: finished) = false := by
  simp [commit, confirmed]

-- A saved collection may have no new events to report. Only an owner
-- with a matching declaration can finish its recovery. The event list
-- belongs to the current boot, independently of the retained keys.
def recoverable (claimed compatible : List Nat) (key : Nat) : Bool :=
  claimed.contains key && compatible.contains key

-- Waiting to claim until a new event arrives can block a fully valid
-- snapshot forever. Even a healthy, stable trial then cannot commit.
theorem idleCounterexample (key : Nat) :
    commit true true true true false
      ([key].map (recoverable [] [key])) = false ∧
    commit true true true true false
      ([key].map (recoverable [key] [key])) = true := by
  simp [commit, confirmed, recoverable]

-- Starting every declared owner removes the event dependency. For an
-- otherwise qualified trial, compatibility remains necessary for every
-- saved collection, including those whose writers are idle.
theorem registered (saved declared compatible : List Nat)
    (owned : ∀ key ∈ saved, key ∈ declared) :
    commit true true true true false (saved.map (recoverable declared compatible)) = true ↔
      ∀ key ∈ saved, key ∈ compatible := by
  simp [commit, confirmed, List.all_eq_true, recoverable]
  exact ⟨fun h key mem => (h key mem).2, fun h key mem => ⟨owned key mem, h key mem⟩⟩

end Upgrade

#print axioms Upgrade.idleCounterexample
#print axioms Upgrade.registered
#print axioms Upgrade.exactWithoutReaders
#print axioms Upgrade.displayDecidesNothing
#print axioms Upgrade.explicitApproval
#print axioms Upgrade.preserved
#print axioms Upgrade.removable
#print axioms Upgrade.required
#print axioms Upgrade.noTimer
#print axioms Handoff.backed
#print axioms Handoff.survivesCut
#print axioms Handoff.diskAlone
#print axioms Handoff.checkpointRequiresEvidence
#print axioms Handoff.timeoutWithoutReceipt
#print axioms Handoff.volatileRequiresAdmission
#print axioms Navigation.inferredCause
#print axioms Navigation.preservesFields
#print axioms Navigation.sameRecovery
#print axioms Navigation.writingCauseLosesRow
#print axioms admissible
#print axioms newer
#print axioms neverRelabel
#print axioms keepsLive
#print axioms trace
#print axioms coverage
end Continuity

/- An address includes the collection and the object hash. A snapshot
   names all its required addresses, including the change and both trees.
   The durable chain is independent of this live publication index. -/
namespace Continuity.Window

abbrev Address := Nat × Nat
abbrev Snapshot := List Address

def needs (visible : List Snapshot) (a : Address) : Prop :=
  ∃ snapshot ∈ visible, a ∈ snapshot

def retire (old : Snapshot) (rest : List Snapshot) (incoming : Snapshot) (a : Address) : Prop :=
  a ∈ old ∧ ¬ needs (rest ++ [incoming]) a

theorem reused {old incoming : Snapshot} {rest : List Snapshot} {a : Address}
    (shared : a ∈ incoming) : ¬ retire old rest incoming a := by
  exact fun removed => removed.2 ⟨incoming, by simp, shared⟩

theorem stillNeeded {old incoming : Snapshot} {rest : List Snapshot} {a : Address}
    (shared : needs rest a) : ¬ retire old rest incoming a := by
  obtain ⟨s, hs, ha⟩ := shared
  exact fun removed => removed.2 ⟨s, List.mem_append_left _ hs, ha⟩

-- Starting with exactly the reachable set, supplying the incoming
-- addresses and retiring only the last references maintains exactness.
theorem exactAfterRotation (old incoming : Snapshot) (rest : List Snapshot) (a : Address) :
    ((needs (old :: rest) a ∨ a ∈ incoming) ∧ ¬ retire old rest incoming a) ↔
      needs (rest ++ [incoming]) a := by
  have cons : needs (old :: rest) a ↔ a ∈ old ∨ needs rest a := by
    simp [needs, or_and_right, exists_or]
  have append : needs (rest ++ [incoming]) a ↔ needs rest a ∨ a ∈ incoming := by
    simp [needs, or_and_right, exists_or]
  rw [cons, retire, append]
  grind

theorem bounded (old incoming : Snapshot) (rest : List Snapshot) (width : Nat)
    (full : (old :: rest).length = width) : (rest ++ [incoming]).length = width := by
  simpa using full

#print axioms reused
#print axioms stillNeeded
#print axioms exactAfterRotation
#print axioms bounded
end Continuity.Window

namespace Continuity.Opening

-- Selection uses a reader's disclosed schema. Absence, including
-- non-disclosure, cannot entitle an extra body to cross the socket.
variable {Key Body : Type}

def select (marked : Key → Bool) (disclose : Key → Option Body) (key : Key) : Option Body :=
  if marked key then disclose key else none

theorem sameMarked (marked : Key → Bool) (disclose : Key → Option Body) (key : Key) :
    select marked (select marked disclose) key = select marked disclose key := by
  cases h : marked key <;> simp [select, h]

theorem noExtraAuthority {marked : Key → Bool} {disclose : Key → Option Body}
    {key : Key} {body : Body} (shown : select marked disclose key = some body) :
    marked key = true ∧ disclose key = some body := by
  simpa [select] using shown

theorem unrelated (marked : Key → Bool) (left right : Key → Option Body)
    (agree : ∀ k, marked k = true → left k = right k) :
    select marked left = select marked right := by
  funext k
  unfold select
  split
  · exact agree k (by assumption)
  · rfl

-- A deferred count must use the same projection at every key, including
-- the grant, masks and visibility of link targets at the opening.
def bytes (keys : List Key) (project : Key → Option Nat) : Nat :=
  (keys.filterMap project).sum

theorem detached (keys : List Key) (captured original : Key → Option Nat)
    (same : ∀ k ∈ keys, captured k = original k) :
    bytes keys captured = bytes keys original := by
  unfold bytes
  induction keys with
  | nil => rfl
  | cons k ks ih =>
    simp only [List.filterMap_cons, same k (by simp)]
    have tail := ih (fun x hx => same x (List.mem_cons_of_mem _ hx))
    cases original k <;> simp [tail]

#print axioms sameMarked
#print axioms noExtraAuthority
#print axioms unrelated
#print axioms detached

-- A final opening includes every disclosed persistent declaration, even
-- for a collection with no rows. Reconciliation may make a narrower cut.
theorem finalCut (persistent needed : Key → Bool) (disclose : Key → Option Body)
    (covered : ∀ k, needed k = true → persistent k = true) :
    select needed (select persistent disclose) = select needed disclose := by
  funext k
  cases h : needed k with
  | false => simp [select, h]
  | true => simp [select, h, covered k h]

#print axioms finalCut
end Continuity.Opening

namespace Continuity.Refresh

-- Body includes the revision and every field used by a watch. The mask
-- and link paths depend on the schema. Grants to targets may change
-- independently, even when the source record does not change.
variable {Body Target : Type}

def project (inspect secret : Bool) (mask : Body → Body) (links : Body → List Target)
    (filter : Body → List Target → Body) (allowed : Target → Bool) (row : Body) : Option Body :=
  if inspect && !secret then
    let shown := mask row
    match links shown with
    | [] => some shown
    | targets => some (filter shown (targets.filter allowed))
  else none

theorem independent (mask : Body → Body) (links : Body → List Target)
    (filter : Body → List Target → Body) (before after : Target → Bool) (row : Body)
    (noTarget : links (mask row) = [])
    (verbatim : project true false mask links filter before row = some row) :
    project true false mask links filter after row = some row := by
  simpa [project, noTarget] using
    (show mask row = row by simpa [project, noTarget] using verbatim)

theorem withdraw (inspect secret : Bool) (mask : Body → Body) (links : Body → List Target)
    (filter : Body → List Target → Body) (allowed : Target → Bool) (row : Body)
    (hidden : inspect = false ∨ secret = true) :
    project inspect secret mask links filter allowed row = none := by
  rcases hidden with h | h <;> simp [project, h]

-- The first disclosure can supply the witness. No reader needs to wait
-- for a writer to leave before learning whether a row has dependencies.
-- Reusing that witness never reuses the old permission.
theorem firstDisclosure (inspect secret : Bool) (mask : Body → Body)
    (links : Body → List Target) (filter : Body → List Target → Body)
    (before after : Target → Bool) (row : Body)
    (noTarget : links (mask row) = [])
    (verbatim : project true false mask links filter before row = some row) :
    project inspect secret mask links filter after row =
      (if inspect && !secret then some row else none) := by
  cases inspect <;> cases secret
  · rfl
  · rfl
  · exact independent mask links filter before after row noTarget verbatim
  · rfl

-- A previously readable target is a dependency even if the last
-- projection returned the entire source verbatim.
theorem linkCounterexample :
    ∃ (row : List Bool) (links : List Bool → List Bool),
      project true false id links (fun _ xs => xs) (fun _ => true) row = some row ∧
      project true false id links (fun _ xs => xs) (fun _ => false) row ≠ some row := by
  exact ⟨[true], id, rfl, by decide⟩

#print axioms independent
#print axioms withdraw
#print axioms firstDisclosure
#print axioms linkCounterexample
end Continuity.Refresh

namespace Continuity.Window

-- Each visible snapshot contributes at most one reference to an address.
def hits (a : Address) (s : Snapshot) : Nat := if a ∈ s then 1 else 0

def refs (a : Address) : List Snapshot → Nat
  | [] => 0
  | s :: rest => hits a s + refs a rest

theorem positive (a : Address) (ss : List Snapshot) :
    refs a ss > 0 ↔ needs ss a := by
  induction ss with
  | nil => simp [refs, needs]
  | cons s ss ih =>
    have cons : needs (s :: ss) a ↔ a ∈ s ∨ needs ss a := by
      simp [needs, or_and_right, exists_or]
    rw [cons, refs, ← ih]
    unfold hits
    split <;> simp_all <;> omega

theorem appendOne (a : Address) (ss : List Snapshot) (s : Snapshot) :
    refs a (ss ++ [s]) = refs a ss + hits a s := by
  induction ss <;> simp_all [refs, Nat.add_assoc]

-- Increment incoming before decrementing outgoing. Even an address
-- shared only by the two ends never temporarily loses its last owner.
theorem countRotation (a : Address) (old incoming : Snapshot) (rest : List Snapshot) :
    refs a (old :: rest) + hits a incoming - hits a old =
      refs a (rest ++ [incoming]) := by
  rw [refs, appendOne]
  omega

theorem zeroExactlyRetired (a : Address) (old incoming : Snapshot) (rest : List Snapshot)
    (held : a ∈ old) :
    refs a (old :: rest) + hits a incoming - 1 = 0 ↔ retire old rest incoming a := by
  have one : hits a old = 1 := by simp [hits, held]
  rw [← one, countRotation, retire, ← positive]
  simp [held]

#print axioms positive
#print axioms countRotation
#print axioms zeroExactlyRetired
end Continuity.Window

namespace Continuity.Lifecycle
open Handoff

-- Only installed nodes with an admitted request are in this model.
-- A missing read is retryable. A conflicting answer or an exhausted
-- budget stops this attempt even if a good answer appears later.
structure Sample where
  live : Option Evidence
  durable : Cut
  inBudget : Bool

inductive Poll where
  | missing
  | observed (sample : Sample)
  | stop

def accepts (e : Evidence) (s : Sample) : Prop :=
  s.inBudget = true ∧ s.live = some e ∧ receipt s.durable = some e

instance (e : Evidence) (s : Sample) : Decidable (accepts e s) := by
  unfold accepts
  infer_instance

def checkpoint (e : Evidence) : List Poll → Option Sample
  | .missing :: rest => checkpoint e rest
  | .observed s :: _ => if accepts e s then some s else none
  | _ => none

theorem safe {e : Evidence} {s : Sample} (ps : List Poll)
    (ok : checkpoint e ps = some s) :
    s.inBudget = true ∧ s.live = some e ∧ s.durable.row = some e ∧
      s.durable.aside = false ∧ ∃ n, s.durable.frame = some n ∧ s.durable.index = some n := by
  induction ps with
  | nil => contradiction
  | cons p rest ih =>
    cases p with
    | missing => exact ih ok
    | stop => contradiction
    | observed x =>
      simp only [checkpoint] at ok
      split at ok
      · rename_i h
        cases ok
        exact ⟨h.1, h.2.1, backed _ _ h.2.2⟩
      · contradiction

theorem afterLoss (e : Evidence) (n : Nat) (rest : List Poll) :
    checkpoint e (List.replicate n .missing ++ rest) = checkpoint e rest := by
  induction n <;> simp_all [List.replicate_succ, checkpoint]

theorem irreversibleStop (e : Evidence) (n : Nat) (rest : List Poll) :
    checkpoint e (List.replicate n .missing ++ .stop :: rest) = none := by
  rw [afterLoss]
  rfl

-- A checkable recovery path across a power cut. Progress depends on
-- the observer receiving a timely witness and a compatible writer.
theorem progress (e : Evidence) (n : Nat) (s : Sample) (rest : List Poll)
    (ok : accepts e s) (writer : Claim) (valid : agrees e writer) :
    checkpoint e (List.replicate n .missing ++ .observed s :: rest) = some s ∧
    afterCut s.durable writer = some e.value := by
  constructor
  · simp [afterLoss, checkpoint, ok]
  · exact survivesCut _ _ _ ok.2.2 valid

theorem permitsHandoff (e : Evidence) (s : Sample) (op : Operation) (ok : accepts e s) :
    Handoff.decide op e s.live s.durable true false (!s.inBudget) = .checkpointed := by
  simp [Handoff.decide, ok.1, ok.2.1, ok.2.2]

def mayCommit (identity restored management running recorded rechecked : Bool) : Bool :=
  identity && restored && management && running && recorded && rechecked

theorem commitNeedsManagement (i r m h w v : Bool) (ok : mayCommit i r m h w v = true) :
    m = true ∧ r = true ∧ v = true := by
  simp [mayCommit] at ok
  exact ⟨ok.1.1.1.2, ok.1.1.1.1.2, ok.2⟩

#print axioms safe
#print axioms irreversibleStop
#print axioms progress
#print axioms permitsHandoff
#print axioms commitNeedsManagement
end Continuity.Lifecycle

namespace Continuity.Installation

-- An ideal extend-only register, newest event first. Equal histories
-- stand for equal TPM values under the commitment binding assumption.
inductive Event where
  | install (slot : Nat)
  | boot
  | change (id : Nat)
  deriving DecidableEq

abbrev Index := List Event

def commit (approved synced : Bool) (before live : Index) (slot : Nat) : Option Index :=
  if approved && synced && before == live then some (.install slot :: live) else none

theorem commitExtends (approved synced : Bool) (before live after : Index) (slot : Nat)
    (h : commit approved synced before live slot = some after) :
    approved = true ∧ synced = true ∧ before = live ∧ after = .install slot :: live := by
  unfold commit at h
  split at h
  · rename_i guard
    simp only [Bool.and_eq_true, beq_iff_eq] at guard
    exact ⟨guard.1.1, guard.1.2, guard.2, (Option.some.inj h).symm⟩
  · contradiction

-- A disk saved at any checkpoint up to the replacement cannot match
-- the new checkpoint, even after more boots and changes.
theorem priorRejected (approved synced : Bool) (before live after prior earlier later : Index)
    (slot : Nat) (old : before = earlier ++ prior)
    (h : commit approved synced before live slot = some after) :
    later ++ after ≠ prior := by
  obtain ⟨_, _, same, advanced⟩ := commitExtends approved synced before live after slot h
  intro replay
  rw [advanced, ← same, old] at replay
  have size := congrArg List.length replay
  simp only [List.length_append, List.length_cons] at size
  omega

-- The receipt is recomputed from the sole first slot. Only uncommitted
-- empty boot frames may be present during a retry.
def accepts {α : Type} [DecidableEq α] (empty : Bool) (receipt live : Option α) : Bool :=
  decide (empty = true ∧ receipt.isSome = true ∧ receipt = live)

theorem exact {α : Type} [DecidableEq α] (empty : Bool) (receipt live : Option α)
    (h : accepts empty receipt live = true) :
    empty = true ∧ ∃ c, receipt = some c ∧ live = some c := by
  cases receipt with
  | none => simp [accepts] at h
  | some c =>
    have ok := of_decide_eq_true h
    exact ⟨ok.1, c, rfl, ok.2.2.symm⟩

theorem bound (empty : Bool) (before actual : Index) (slot other : Nat)
    (h : accepts empty (some (Event.install slot :: before))
      (some (Event.install other :: actual)) = true) :
    empty = true ∧ slot = other ∧ before = actual := by
  simpa [accepts] using h

def start (empty : Bool) (receipt : Option Index) (live : Index) : Option Index :=
  if accepts empty receipt (some live) then some (.boot :: live) else none

theorem consumed (empty : Bool) (receipt : Option Index) (live next later : Index)
    (h : start empty receipt live = some next) :
    accepts true receipt (some (later ++ next)) = false := by
  unfold start at h
  split at h
  · rename_i ok
    have eq := (of_decide_eq_true ok).2.2
    cases h
    have longer : live ≠ later ++ Event.boot :: live := by
      intro same
      have size := congrArg List.length same
      simp only [List.length_append, List.length_cons] at size
      omega
    simp [accepts, eq, longer]
  · contradiction

-- Conditional progress needs the write and TPM response to complete.
-- A crash before the boot extend leaves the same inputs for another try.
theorem progress (live : Index) (slot : Nat) :
    let after := Event.install slot :: live
    commit true true live live slot = some after ∧
      start true (some after) after = some (.boot :: after) := by
  simp [commit, start, accepts]

#print axioms commitExtends
#print axioms priorRejected
#print axioms exact
#print axioms bound
#print axioms consumed
#print axioms progress
end Continuity.Installation
