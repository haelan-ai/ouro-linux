-- SPDX-License-Identifier: MPL-2.0

/- A library of definitions. A key includes its publisher and version. The
   intake checks a grant supplied by its caller and looks up each reference
   in the previous catalog. The same rule applies to the first entry.

   The catalog is an append-only history shown newest first. Position in
   the history gives each admitted entry a permanent serial number. -/
namespace Definitions

structure Key where
  publisher : String
  subject : String
  version : Nat
  deriving DecidableEq

structure Proposal where
  author : String
  key : Key
  title : String
  uses : List Key
  deriving DecidableEq

structure Entry where
  written : Proposal
  serial : Nat
  deriving DecidableEq

abbrev Catalog := List Entry

structure Grants where
  publish : String → Key → Bool
  read : String → Key → Bool

def lookup (c : Catalog) (key : Key) : Option Entry :=
  c.find? fun e => decide (e.written.key = key)

def accepts (g : Grants) (c : Catalog) (p : Proposal) : Bool :=
  g.publish p.author p.key && (lookup c p.key).isNone &&
    p.uses.all (fun k => (lookup c k).isSome)

def submit (g : Grants) (c : Catalog) (p : Proposal) : Catalog :=
  if accepts g c p then ⟨p, c.length⟩ :: c else c

def run (g : Grants) (c : Catalog) (ps : List Proposal) :=
  ps.foldl (submit g) c

theorem accepted (g : Grants) (c : Catalog) (p : Proposal) :
    accepts g c p = true ↔
      g.publish p.author p.key = true ∧ lookup c p.key = none ∧
      ∀ k ∈ p.uses, ∃ e, lookup c k = some e := by
  simp [accepts, and_assoc, List.all_eq_true, Option.isSome_iff_exists]

theorem noSelfApproval (g : Grants) (c : Catalog) (p : Proposal)
    (absent : g.publish p.author p.key = false) : submit g c p = c := by
  simp [submit, accepts, absent]

theorem noReplacement (g : Grants) (c : Catalog) (p : Proposal) (e : Entry)
    (old : lookup c p.key = some e) : submit g c p = c := by
  simp [submit, accepts, old]

theorem stable (g : Grants) (c : Catalog) (p : Proposal) {k : Key} {e : Entry}
    (old : lookup c k = some e) : lookup (submit g c p) k = some e := by
  unfold submit
  split
  · rename_i ok
    have fresh := ((accepted g c p).mp ok).2.1
    have distinct : p.key ≠ k := by
      intro eq
      rw [eq, old] at fresh
      contradiction
    simpa [lookup, distinct] using old
  · exact old

theorem preserved (g : Grants) (ps : List Proposal) (c : Catalog) {k : Key} {e : Entry}
    (old : lookup c k = some e) : lookup (run g c ps) k = some e := by
  induction ps generalizing c with
  | nil => exact old
  | cons p ps ih => exact ih _ (stable g c p old)

/-- Every new entry comes from one of the submitted, authorized proposals. -/
theorem origin (g : Grants) (ps : List Proposal) (c : Catalog) {k : Key} {e : Entry}
    (found : lookup (run g c ps) k = some e) :
    lookup c k = some e ∨
      (e.written ∈ ps ∧ e.written.key = k ∧ g.publish e.written.author k = true) := by
  induction ps generalizing c with
  | nil => exact Or.inl found
  | cons p ps ih =>
    rcases ih (submit g c p) found with here | ⟨mem, key, allowed⟩
    · by_cases ok : accepts g c p = true
      · by_cases same : p.key = k
        · simp [submit, ok, lookup, same] at here
          subst e
          have granted := ((accepted g c p).mp ok).1
          exact Or.inr ⟨by simp, same, same ▸ granted⟩
        · exact Or.inl (by simpa [submit, ok, lookup, same] using here)
      · exact Or.inl (by simpa [submit, ok] using here)
    · exact Or.inr ⟨by simp [mem], key, allowed⟩

/-- Every visible definition has an earlier entry for each of its references.
    Strict descent of the serial number rules out cycles. -/
def Ordered (c : Catalog) : Prop :=
  ∀ k e, lookup c k = some e →
    e.serial < c.length ∧
    ∀ r ∈ e.written.uses, ∃ prior, lookup c r = some prior ∧ prior.serial < e.serial

theorem orderedStep (g : Grants) (p : Proposal) {c : Catalog}
    (before : Ordered c) : Ordered (submit g c p) := by
  intro k e found
  by_cases ok : accepts g c p = true
  · have added : submit g c p = ⟨p, c.length⟩ :: c := by simp [submit, ok]
    rw [added] at found
    by_cases same : p.key = k
    · simp [lookup, same] at found
      subst e
      refine ⟨by simp [added], ?_⟩
      intro r used
      obtain ⟨prior, earlier⟩ := ((accepted g c p).mp ok).2.2 r used
      exact ⟨prior, stable g c p earlier, (before r prior earlier).1⟩
    · have old : lookup c k = some e := by simpa [lookup, same] using found
      obtain ⟨lt, refs⟩ := before k e old
      refine ⟨by simpa [added] using Nat.lt_succ_of_lt lt, ?_⟩
      intro r used
      obtain ⟨prior, earlier, older⟩ := refs r used
      exact ⟨prior, stable g c p earlier, older⟩
  · have unchanged : submit g c p = c := by simp [submit, ok]
    rw [unchanged] at found ⊢
    exact before k e found

theorem ordered (g : Grants) (ps : List Proposal) {c : Catalog}
    (before : Ordered c) : Ordered (run g c ps) := by
  induction ps generalizing c with
  | nil => exact before
  | cons p ps ih => exact ih (orderedStep g p before)

theorem fromEmpty (g : Grants) (ps : List Proposal) : Ordered (run g [] ps) :=
  ordered g ps (by simp [Ordered, lookup])

/-- One or more references, always following a definition to what it uses. -/
inductive Follows (c : Catalog) : Key → Key → Prop where
  | edge {k r e} : lookup c k = some e → r ∈ e.written.uses → Follows c k r
  | next {k r z} : Follows c k r → Follows c r z → Follows c k z

theorem earlier {c : Catalog} (valid : Ordered c) {k r} (path : Follows c k r) :
    ∃ a b, lookup c k = some a ∧ lookup c r = some b ∧ b.serial < a.serial := by
  induction path with
  | edge found uses =>
    obtain ⟨b, prior, lt⟩ := (valid _ _ found).2 _ uses
    exact ⟨_, b, found, prior, lt⟩
  | next _ _ left right =>
    obtain ⟨a, b, ka, rb, ba⟩ := left
    obtain ⟨b', d, rb', zd, db⟩ := right
    have same := Option.some.inj (rb.symm.trans rb')
    subst b'
    exact ⟨a, d, ka, zd, Nat.lt_trans db ba⟩

theorem noCycle (g : Grants) (ps : List Proposal) (k : Key) :
    ¬ Follows (run g [] ps) k k := by
  intro path
  obtain ⟨a, b, ka, kb, lt⟩ := earlier (fromEmpty g ps) path
  have same := Option.some.inj (ka.symm.trans kb)
  subst b
  exact Nat.lt_irrefl _ lt

/-- A visible title comes from an authorized read. The author of the
    referring definition cannot authorize a reader of its references. -/
def title (g : Grants) (who : String) (c : Catalog) (k : Key) : Option String :=
  if g.read who k then (lookup c k).map (·.written.title) else none

def references (g : Grants) (who : String) (c : Catalog) (e : Entry) : List (Key × String) :=
  e.written.uses.filterMap fun k => (title g who c k).map (k, ·)

def view (g : Grants) (who : String) (c : Catalog) (k : Key) :
    Option (String × List (Key × String)) := do
  let label ← title g who c k
  let e ← lookup c k
  return (label, references g who c e)

theorem readRequired {g : Grants} {who : String} {c : Catalog} {k : Key} {v}
    (shown : view g who c k = some v) :
    g.read who k = true ∧ ∀ pair ∈ v.2, g.read who pair.1 = true := by
  cases grant : g.read who k with
  | false => simp [view, title, grant] at shown
  | true =>
    cases atKey : lookup c k with
    | none => simp [view, title, grant, atKey] at shown
    | some e =>
      simp [view, title, grant, atKey] at shown
      subst v
      refine ⟨rfl, ?_⟩
      intro pair member
      obtain ⟨r, _, visible⟩ := List.mem_filterMap.mp member
      cases h : g.read who r with
      | false => simp [title, h] at visible
      | true =>
        obtain ⟨label, _, eq⟩ := Option.map_eq_some_iff.mp visible
        subst pair
        exact h

private theorem sameFilter {α β : Type} (xs : List α) (f g : α → Option β)
    (same : ∀ x ∈ xs, f x = g x) : xs.filterMap f = xs.filterMap g := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    have head := same x (by simp)
    have tail := ih fun y mem => same y (by simp [mem])
    simp [List.filterMap_cons, head, tail]

/-- Under any fixed read policy, all old views are preserved, including
    refusals, the order of entries and which references are visible. -/
theorem sameView (writers readers : Grants) (ps : List Proposal) (who : String)
    {c : Catalog} {k : Key} {e : Entry} (valid : Ordered c) (old : lookup c k = some e) :
    view readers who (run writers c ps) k = view readers who c k := by
  have refs : references readers who (run writers c ps) e = references readers who c e := by
    apply sameFilter
    intro r member
    obtain ⟨prior, earlier, _⟩ := (valid k e old).2 r member
    simp [title, preserved writers ps c earlier, earlier]
  simp [view, title, preserved writers ps c old, old, refs]

namespace Garden

def volume : Key := ⟨"measures", "Volume", 1⟩
def nectar : Key := ⟨"garden", "Nectar", 1⟩
def measure : Proposal := ⟨"Ada", volume, "Volume", []⟩
def flower : Proposal := ⟨"Ben", nectar, "Nectar per flower", [volume]⟩

def permissions : Grants where
  publish a k := decide ((a = "Ada" ∧ k = volume) ∨ (a = "Ben" ∧ k = nectar))
  read a k := decide (a = "Cy" ∨ (a = "Ben" ∧ k = nectar))

def garden := run permissions [] [measure, flower]

theorem extensionWorks :
    view permissions "Cy" garden nectar =
      some ("Nectar per flower", [(volume, "Volume")]) ∧
    view permissions "Ben" garden nectar = some ("Nectar per flower", []) ∧
    view permissions "Ada" garden nectar = none := by decide +kernel

theorem forwardReferenceRefused :
    lookup (run permissions [] [flower, measure]) nectar = none := by decide +kernel

/-- If admission allowed a missing dependency, publishing a new definition
    could silently change a view of an older one. -/
theorem danglingReference :
    let invalid : Catalog := [⟨flower, 0⟩]
    view permissions "Cy" invalid nectar ≠
      view permissions "Cy" (submit permissions invalid measure) nectar := by decide +kernel

end Garden

end Definitions
