-- SPDX-License-Identifier: MPL-2.0

import Foundation.Definitions

/- The platform supplies checked classifications of definition records,
   a snapshot of active entries and a decision about this writer. Each
   field requires an exact version. A schema cannot satisfy its own needs. -/
namespace Admission
open Definitions

inductive Role where
  | fact | measurement | count | unit | refinement | other
  deriving DecidableEq

inductive Need where
  | fact | measurement | count | unit
  deriving DecidableEq

abbrev Requirement := Key × Need

structure Snapshot where
  catalog : Catalog
  role : Proposal → Role
  live : Key → Bool

def parent : Role → Need → Option Need
  | .refinement, .fact => some .fact
  | .refinement, .measurement => some .measurement
  | .unit, .unit => some .count
  | .count, .count => some .measurement
  | _, _ => none

def root : Role → Need → Bool
  | .fact, .fact | .measurement, .measurement => true
  | _, _ => false

/-- Fuel counts available entries. A well-ordered chain descends in
    serial number on every edge, including the bootstrap entries. -/
def resolves (s : Snapshot) : Nat → Requirement → Bool
  | 0, _ => false
  | n+1, (k, need) =>
    match lookup s.catalog k with
    | none => false
    | some e =>
      s.live k && match e.written.uses with
      | [] => root (s.role e.written) need
      | [p] => match parent (s.role e.written) need with
        | none => false
        | some wanted => resolves s n (p, wanted)
      | _ => false

def admits (s : Snapshot) (writer : Bool) (batch : List Requirement) :=
  writer && batch.all (resolves s s.catalog.length)

theorem admitted (s : Snapshot) (writer : Bool) (batch : List Requirement) :
    admits s writer batch = true ↔ writer = true ∧
    ∀ r ∈ batch, resolves s s.catalog.length r = true := by
  simp [admits, List.all_eq_true]

theorem noAuthority (s : Snapshot) (batch : List Requirement) : admits s false batch = false :=
  rfl

theorem atomic (s : Snapshot) (writer : Bool) (batch : List Requirement)
    {r : Requirement} (member : r ∈ batch) (missing : resolves s s.catalog.length r = false) :
    admits s writer batch = false := by
  apply Bool.eq_false_iff.mpr
  intro ok
  have yes := ((admitted s writer batch).mp ok).2 r member
  simp [missing] at yes

theorem present {s : Snapshot} {n : Nat} {k : Key} {r : Need}
    (ok : resolves s n (k, r) = true) :
    s.live k = true ∧ ∃ e, lookup s.catalog k = some e := by
  cases n with
  | zero => contradiction
  | succ n =>
    cases found : lookup s.catalog k with
    | none => simp [resolves, found] at ok
    | some e =>
      simp only [resolves, found, Bool.and_eq_true] at ok
      exact ⟨ok.1, e, rfl⟩

/-- A resolved child cannot conceal a missing or withdrawn ancestor. -/
theorem ancestry {s : Snapshot} {k p : Key} (path : Follows s.catalog k p)
    {n : Nat} {r : Need} (ok : resolves s n (k, r) = true) :
    ∃ m need, resolves s m (p, need) = true := by
  induction path generalizing n r with
  | edge found used =>
    cases n with
    | zero => contradiction
    | succ n =>
      simp only [resolves, found, Bool.and_eq_true] at ok
      have step := ok.2
      split at step
      · rename_i empty
        simp [empty] at used
      · rename_i prior one
        simp [one] at used
        subst prior
        split at step
        · contradiction
        · exact ⟨n, _, step⟩
      · contradiction
  | next _ _ first last =>
    obtain ⟨_, _, middle⟩ := first ok
    exact last middle

/-- If an ancestor is outside the writer's view, the decision is always
    refusal, even for a writer with a valid claim on the output. -/
theorem blockedAncestor {s : Snapshot} {writer : Bool} {batch : List Requirement}
    {k p : Key} {r : Need} (member : (k, r) ∈ batch) (path : Follows s.catalog k p)
    (blocked : s.live p = false) : admits s writer batch = false := by
  cases decision : admits s writer batch with
  | false => rfl
  | true =>
    obtain ⟨_, _, ok⟩ := ancestry path (((admitted _ _ _).mp decision).2 _ member)
    have seen := (present ok).1
    simp [blocked] at seen

/-- Later admissions can neither redirect an exact reference nor change
    a resolved chain. The caller still has to recheck liveness. -/
theorem preservedResolution (s t : Snapshot)
    (extendsCatalog : ∀ k e, lookup s.catalog k = some e → lookup t.catalog k = some e)
    (same : s.role = t.role) (available : ∀ k, s.live k = true → t.live k = true)
    {m n : Nat} (more : m ≤ n) {r : Requirement} (ok : resolves s m r = true) :
    resolves t n r = true := by
  induction m generalizing n r with
  | zero => contradiction
  | succ m ih =>
    cases n with
    | zero => omega
    | succ n =>
      obtain ⟨k, need⟩ := r
      obtain ⟨live, e, found⟩ := present ok
      simp only [resolves, found, live, Bool.true_and] at ok
      simp only [resolves, extendsCatalog k e found, available k live, Bool.true_and, ← same]
      cases links : e.written.uses with
      | nil => simpa only [links] using ok
      | cons p tail =>
        cases tail with
        | cons _ _ => simp [links] at ok
        | nil =>
          cases next : parent (s.role e.written) need with
          | none => simp [links, next] at ok
          | some role =>
            simp only [links, next] at ok
            simp only
            exact ih (Nat.le_of_succ_le_succ more) ok

private theorem lengthGrows (g : Grants) (c : Catalog) (ps : List Proposal) :
    c.length ≤ (run g c ps).length := by
  induction ps generalizing c with
  | nil => exact Nat.le_refl _
  | cons p ps ih =>
    have step : c.length ≤ (submit g c p).length := by
      unfold submit
      split <;> simp
    exact Nat.le_trans step (ih (submit g c p))

/-- Once the release resolves a schema, no sequence of later publications
    can invalidate it while its bootstrap definitions stay available.
    The writer decision remains an independent input to each new claim. -/
theorem bootstrap (boot later : Grants) (seed additions : List Proposal)
    (role : Proposal → Role) (live : Key → Bool)
    (ready : ∀ k, (lookup (run boot [] seed) k).isSome = true → live k = true)
    (batch : List Requirement)
    (ok : admits ⟨run boot [] seed, role, fun k => (lookup (run boot [] seed) k).isSome⟩
      true batch = true) (writer : Bool) :
    admits ⟨run later (run boot [] seed) additions, role, live⟩ writer batch = writer := by
  cases writer with
  | false => exact noAuthority _ _
  | true =>
    refine (admitted _ _ _).mpr ⟨rfl, ?_⟩
    intro r member
    exact preservedResolution
      ⟨run boot [] seed, role, fun k => (lookup (run boot [] seed) k).isSome⟩
      ⟨run later (run boot [] seed) additions, role, live⟩
      (fun _ _ h => preserved later additions _ h) rfl ready
      (lengthGrows later _ additions) (((admitted _ _ _).mp ok).2 r member)

/-- Both sources of definitions passed through the earlier intake under
    their own grants. A proposed schema contributes no new entries. -/
theorem source (boot later : Grants) (seed additions : List Proposal)
    (role : Proposal → Role) (live : Key → Bool) (writer : Bool) (batch : List Requirement)
    (ok : admits ⟨run later (run boot [] seed) additions, role, live⟩ writer batch = true)
    {k : Key} {r : Need} (uses : (k,r) ∈ batch) :
    writer = true ∧ live k = true ∧
    ∃ p, p.key = k ∧ ((p ∈ seed ∧ boot.publish p.author k = true) ∨
                      (p ∈ additions ∧ later.publish p.author k = true)) := by
  obtain ⟨granted, all⟩ := (admitted _ _ _).mp ok
  obtain ⟨active, e, found⟩ := present (all (k,r) uses)
  refine ⟨granted, active, e.written, ?_⟩
  rcases origin later additions (run boot [] seed) found with old | ⟨added, eq, permission⟩
  · rcases origin boot seed [] old with empty | ⟨initial, eq, permission⟩
    · simp [lookup] at empty
    · exact ⟨eq, Or.inl ⟨initial, permission⟩⟩
  · exact ⟨eq, Or.inr ⟨added, permission⟩⟩

end Admission
