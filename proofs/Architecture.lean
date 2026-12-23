-- SPDX-License-Identifier: MPL-2.0

/-!
Can a library that runs on a node quietly start depending on a build tool?
Looking only at the node's own imports would miss an indirect dependency.
Here we check every direct dependency and derive a bound for every path.

The input is a complete graph of dependencies within the distribution.
Rust reads the manifests and assigns each package a role and a kind of
access. This model starts at those assignments. An import of the separate
portable library lies outside this graph and has its own check.
-/
namespace Architecture

inductive Role where
  | protocol | platform | controllers | reasoning | clients | records | tools
  deriving DecidableEq

-- The platform and the record libraries can use each other. Putting them
-- at the same level lets us check both directions without imposing an
-- order on their source directories.
def Role.level : Role → Nat
  | .protocol => 0
  | .platform | .records => 1
  | .controllers => 2
  | .reasoning => 3
  | .clients => 4
  | .tools => 5

-- The record libraries have no common gateway. Build tools inspect
-- implementations directly, and only other tools can depend on them.
def Role.layered (r : Role) : Bool :=
  decide (r ≠ .records ∧ r ≠ .tools)

inductive Access where
  | gateway | inner | exception
  deriving DecidableEq

-- Read an edge from the package importing code to the one providing it.
-- An exception is a specific destination allowed past a gateway. Only
-- the last clause depends on it, so the direction rule always applies.
def allowed (source target : Role) (access : Access) : Bool :=
  decide (source ≠ .protocol ∧ target.level ≤ source.level ∧
    ((source.layered = true ∧ target.layered = true ∧ source ≠ target) →
      access ≠ .inner))

/-- Crossing between layers requires a gateway or an explicit exception. -/
theorem gatewayRequired {source target : Role} {access : Access}
    (ok : allowed source target access = true)
    (left : source.layered = true) (right : target.layered = true)
    (different : source ≠ target) :
    access = .gateway ∨ access = .exception := by
  simp only [allowed, decide_eq_true_eq] at ok
  have outside := ok.2.2 ⟨left, right, different⟩
  cases access with
  | gateway => exact Or.inl rfl
  | inner => exact (outside rfl).elim
  | exception => exact Or.inr rfl

structure Placement where
  role : Role
  access : Access

variable {α β : Type}

-- Each edge names two packages. Resolve both ends in the same layout
-- before asking whether the importing package may depend on the other.
def checked (layout : α → Placement) (edges : List (α × α)) : Bool :=
  edges.all fun e => allowed (layout e.1).role (layout e.2).role (layout e.2).access

/-- A dependency path has at least one edge and can be arbitrarily long. -/
inductive Reaches (edges : List (α × α)) : α → α → Prop where
  | direct {a b} : (a, b) ∈ edges → Reaches edges a b
  | join {a b c} : Reaches edges a b → Reaches edges b c → Reaches edges a c

variable {layout : α → Placement} {edges : List (α × α)} {a b : α}

/-- Every path respects the order, including paths through exceptions.
The protocol has no outgoing dependency within the distribution. -/
theorem pathBound (ok : checked layout edges = true) (path : Reaches edges a b) :
    (layout a).role ≠ .protocol ∧ (layout b).role.level ≤ (layout a).role.level := by
  induction path with
  | direct member =>
    unfold checked at ok
    have edge := List.all_eq_true.mp ok _ member
    simp only [allowed, decide_eq_true_eq] at edge
    exact ⟨edge.1, edge.2.1⟩
  | join _ _ first second =>
    exact ⟨first.1, Nat.le_trans second.2 first.2⟩

/-- Even a chain of intermediate libraries cannot introduce a dependency
on a build tool into a production package. -/
theorem toolsStaySeparate (ok : checked layout edges = true)
    (production : (layout a).role ≠ .tools) (path : Reaches edges a b) :
    (layout b).role ≠ .tools := by
  have highest : ∀ r : Role, Role.level .tools ≤ r.level → r = .tools := by
    intro r
    cases r <;> decide
  intro tool
  have bound := (pathBound ok path).2
  rw [tool] at bound
  exact production (highest _ bound)

/-- Move every endpoint and preserve its role and access. The entire
graph keeps its decision, including when the original graph was refused.
Preserving only the role would let a private package become a gateway. -/
theorem relocate (before : α → Placement) (after : β → Placement)
    (move : α → β) (same : ∀ p, after (move p) = before p) (graph : List (α × α)) :
    checked after (graph.map fun e => (move e.1, move e.2)) = checked before graph := by
  unfold checked
  rw [List.all_map]
  apply congrArg (fun test => graph.all test)
  funext e
  change allowed (after (move e.1)).role (after (move e.2)).role
    (after (move e.2)).access = _
  rw [same e.1, same e.2]

/-- A program name selects a binary target. Cargo supplies the list of
packages that actually build that target. Directories and any old build
output play no part in resolving an owner. -/
def uniqueOwner : List β → Option β
  | [owner] => some owner
  | _ => none

theorem exactlyOne {owners : List β} {owner : β} :
    uniqueOwner owners = some owner ↔ owners = [owner] := by
  cases owners with
  | nil => simp [uniqueOwner]
  | cons first rest =>
    cases rest <;> simp [uniqueOwner]

/-- Resolve the entire request before starting the build. Two different
targets can legitimately have the same owning package. -/
def plan (owners : α → List β) : List α → Option (List (α × β))
  | [] => some []
  | target :: targets => do
    let owner ← uniqueOwner (owners target)
    let rest ← plan owners targets
    pure ((target, owner) :: rest)

/-- A successful plan accounts for every requested executable in order.
Each entry names its only producer. The model stops before Cargo runs. -/
theorem exactPlan {owners : α → List β} {targets : List α} {entries : List (α × β)}
    (ok : plan owners targets = some entries) :
    entries.map Prod.fst = targets ∧ ∀ e ∈ entries, owners e.1 = [e.2] := by
  induction targets generalizing entries with
  | nil =>
    simp only [plan, Option.some.injEq] at ok
    subst entries
    simp
  | cons target targets ih =>
    cases h : uniqueOwner (owners target) with
    | none => simp [plan, h] at ok
    | some producer =>
      cases tail : plan owners targets with
      | none => simp [plan, h, tail] at ok
      | some rest =>
        simp [plan, h, tail] at ok
        subst entries
        obtain ⟨mapped, producers⟩ := ih tail
        exact ⟨by simp [mapped], List.forall_mem_cons.mpr ⟨exactlyOne.mp h, producers⟩⟩

#print axioms exactlyOne
#print axioms exactPlan
#print axioms gatewayRequired
#print axioms pathBound
#print axioms toolsStaySeparate
#print axioms relocate

end Architecture
