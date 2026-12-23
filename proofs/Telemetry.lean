-- SPDX-License-Identifier: MPL-2.0

/-!
A graph is a view of a published observation. The model starts after
schema validation and grant resolution. Names are opaque. The sample is
a candidate point for this field and ID, before the current read decision.
-/
namespace Telemetry

structure Target where
  space : Nat
  wire : Nat
  deriving DecidableEq

inductive Role where
  | absent | observed | secret | intent
  deriving DecidableEq

structure Field where
  role : Role
  mark : Bool
  measurement : Bool
  masked : Bool
  input : Bool

-- For an observation, ownership or read reach can expose the schema.
-- A delegate must still be able to read the point for the caller.
structure Access where
  owner : Bool
  reached : Bool
  delegated : Bool

structure View where
  found : Bool
  mark : Bool
  measurement : Bool
  series : Bool
  point : Option Nat
  selected : Bool
  deriving DecidableEq, Repr

def observe (f : Field) (a : Access) (sample : Option Nat) : View :=
  let schema := a.owner || (a.reached && a.delegated)
  let found := decide (f.role = .observed) && schema
  let measured := found && f.measurement
  let graph := measured && !f.masked
  ⟨found, found && f.mark, measured, graph,
    if graph && a.delegated then sample else none,
    found && a.delegated && f.input⟩

-- A point is visible exactly when all checks succeed. This also says
-- when the caller keeps access, even for an unmarked observation.
theorem exactPoint (f : Field) (a : Access) (s : Option Nat) (v : Nat) :
    (observe f a s).point = some v ↔
      f.role = .observed ∧ (a.owner = true ∨ a.reached = true) ∧
      a.delegated = true ∧ f.measurement = true ∧ f.masked = false ∧ s = some v := by
  cases a with
  | mk owner reached delegated =>
    cases delegated <;> simp [observe, and_assoc]

-- A current record may supply a selector even if it is unmarked.
-- This concerns record membership. Field masks still apply separately.
theorem exactInput (f : Field) (a : Access) (s : Option Nat) :
    (observe f a s).selected = true ↔
      f.role = .observed ∧ (a.owner = true ∨ a.reached = true) ∧
      a.delegated = true ∧ f.input = true := by
  cases a with
  | mk owner reached delegated =>
    cases delegated <;> simp [observe, and_assoc]

theorem historyIndependent (f : Field) (a : Access) (s : Option Nat) (b : Bool) :
    observe {f with mark := b} a s =
    {observe f a s with mark := (observe f a s).found && b} := by
  rfl

-- This covers a missing point as well as different retained values.
-- It concerns this field's returned view, not eviction or timing.
theorem hidden (f : Field) (a : Access) (s t : Option Nat)
    (h : f.masked = true ∨ f.role ≠ .observed ∨ f.measurement = false ∨
         a.delegated = false ∨ (a.owner = false ∧ a.reached = false)) :
    observe f a s = observe f a t := by
  rcases h with h | h | h | h | ⟨h, k⟩
  all_goals simp_all [observe]

-- Compare lookups before and after relabeling a complete catalog.
-- The field, permission decisions and any retained point travel together.
structure Entry where
  field : Field
  access : Access
  sample : Option Nat

abbrev Catalog := Target → Entry

def view (db : Catalog) (t : Target) : View :=
  let e := db t
  observe e.field e.access e.sample

def probe (writers : List Target) (reading retained : Target) : Bool :=
  decide (reading ∈ writers ∧ retained ∈ writers)

theorem bothOutputs (writers : List Target) (r k : Target) :
    probe writers r k = true ↔ r ∈ writers ∧ k ∈ writers := by
  simp [probe]

theorem transport (rename : Target → Target)
    (one : ∀ x y, rename x = rename y → x = y)
    (before after : Catalog) (same : ∀ x, after (rename x) = before x)
    (writers : List Target) (r k : Target) :
    view after (rename r) = view before r ∧
    probe (writers.map rename) (rename r) (rename k) = probe writers r k := by
  have member (x : Target) : rename x ∈ writers.map rename ↔ x ∈ writers := by
    rw [List.mem_map]
    constructor
    · rintro ⟨y, hy, eq⟩
      exact one y x eq ▸ hy
    · exact fun h => ⟨x, h, rfl⟩
  simp [view, same, probe, member]

-- A concrete failure if a catalog accidentally aliases two targets.
theorem mergingCanAdmit :
    let r : Target := ⟨1, 2⟩
    let k : Target := ⟨1, 3⟩
    let collapse := fun _ : Target => r
    probe [r] r k = false ∧ probe ([r].map collapse) (collapse r) (collapse k) = true := by
  decide

#print axioms exactPoint
#print axioms exactInput
#print axioms historyIndependent
#print axioms hidden
#print axioms bothOutputs
#print axioms transport
#print axioms mergingCanAdmit

end Telemetry
