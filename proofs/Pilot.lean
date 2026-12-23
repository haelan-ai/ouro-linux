-- SPDX-License-Identifier: MPL-2.0

/- This model covers versioned pairs of requests and answers. A declaration
   comes from a fixed, checked catalog. The observer chooses a view and an
   ID. A choice cannot supply a writer, a lifetime, or a grant. -/
namespace Pilot

inductive Purpose where
  | check | action
  deriving DecidableEq

structure Declaration where
  space : String
  kind : String
  version : String
  purpose : Purpose
  writer : Nat
  seconds : Nat
  deriving DecidableEq

structure Target where
  declared : Declaration
  answer : Bool
  deriving DecidableEq

def Declaration.subject (d : Declaration) := d.space ++ "." ++ d.kind ++ "." ++ d.version

def facet (t : Target) : String :=
  if t.answer then "result" else
    match t.declared.purpose with
    | .check => "check"
    | .action => "action"

def address (t : Target) := t.declared.subject ++ "." ++ facet t

/-- Historical spelling used only to compare permissions before and after the change. -/
def originalWire (t : Target) :=
  t.declared.subject ++ if t.answer then ".state" else ""

def expand (ds : List Declaration) : List Target :=
  ds.flatMap fun d => [⟨d, false⟩, ⟨d, true⟩]

def selectBy (render : Target → String) (xs : List Target) (name : String) :=
  xs.find? fun t => render t == name

def select := selectBy address

/-- All visible addresses in the catalog must be distinct. The selected
    target includes its writer and lifetime, even when two targets yield
    the same permission decision. -/
theorem exactBy (render : Target → String) {xs : List Target} (unique : (xs.map render).Nodup)
    {t : Target} (present : t ∈ xs) : selectBy render xs (render t) = some t := by
  induction xs with
  | nil => simp at present
  | cons a rest ih =>
    simp only [List.map_cons, List.nodup_cons] at unique
    rcases List.mem_cons.mp present with same | later
    · subst t
      simp [selectBy]
    · have different : render a ≠ render t := by
        intro h
        exact unique.1 (h.symm ▸ List.mem_map_of_mem later)
      simpa [selectBy, different] using ih unique.2 later

theorem exact_target {xs : List Target} (unique : (xs.map address).Nodup)
    {t : Target} (present : t ∈ xs) : select xs (address t) = some t :=
  exactBy address unique present

/-- Includes both permissions and refusals for every judge and ID.
    The table may have either ordering, provided the target remains in it. -/
theorem preserves {xs : List Target} (unique : (xs.map address).Nodup)
    {t : Target} (present : t ∈ xs) (id : String)
    {Result : Type} (judge : Target → String → Result) :
    (select xs (address t)).map (fun chosen => judge chosen id) = some (judge t id) := by
  rw [exact_target unique present]
  rfl

/-- A ground witness keeps an empty or ambiguous catalog from passing. -/
def examples := expand [
  ⟨"network", "Resolve", "v1", .check, 1006, 300⟩,
  ⟨"network", "Reset", "v1", .action, 1006, 3600⟩,
  ⟨"time", "Query", "v1", .check, 1007, 300⟩]

theorem populated : examples.length = 6 ∧ (examples.map address).Nodup := by decide +kernel

theorem originalDistinct : (examples.map originalWire).Nodup := by decide +kernel

theorem a_check_cannot_name_the_action :
    select examples "network.Reset.v1.check" = none := by decide +kernel

/-- Only validated grants on the two classes in this experiment.
    A namespace is exact, including all its components. -/
def required (t : Target) : Char := if t.answer then 'r' else 'x'

structure Line where
  letters : List Char
  scope : Option String

def Line.render (line : Line) : String :=
  String.ofList line.letters ++ (line.scope.map (":" ++ ·)).getD ""

def reaches (d : Declaration) (op : Char) (line : Line) : Bool :=
  line.letters.contains op &&
    line.scope.all (fun scope => scope == d.space || scope == d.space ++ "." ++ d.kind)

def may (t : Target) (op : Char) (grant : List Line) : Bool :=
  op == required t && grant.any (reaches t.declared op)

/-- Look up each spelling independently. The declaration is unchanged, and
    a collision in either catalog invalidates the premise. -/
theorem samePermission {xs : List Target} (before : (xs.map originalWire).Nodup)
    (after : (xs.map address).Nodup) {t : Target} (present : t ∈ xs)
    (op : Char) (grant : List Line) :
    (selectBy originalWire xs (originalWire t)).map (fun old => may old op grant) =
    (select xs (address t)).map (fun current => may current op grant) := by
  rw [exactBy originalWire before present, exact_target after present]

theorem run_alone_cannot_read (d : Declaration) (scope : Option String) :
    may ⟨d, true⟩ 'r' [⟨['x'], scope⟩] = false := by
  simp [may, reaches, required]

end Pilot

#print axioms Pilot.exact_target
#print axioms Pilot.preserves
#print axioms Pilot.populated
#print axioms Pilot.a_check_cannot_name_the_action
#print axioms Pilot.run_alone_cannot_read
#print axioms Pilot.originalDistinct
#print axioms Pilot.samePermission
