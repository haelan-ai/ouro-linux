-- SPDX-License-Identifier: MPL-2.0

import Foundation.Identity

/- Membership describes a relationship between two existing records.
   The world is a single authenticated snapshot. Grants in it are already
   admitted. No program may manufacture such a snapshot by drawing a group. -/
namespace Systems
open Foundation (Key)

inductive Right where
  | see (k : Key)
  | inspect (k : Key)
  | link (a b : Key)
  | operate (k : Key)
  deriving DecidableEq

inductive Fact where
  | entry (k : Key)
  | member (a b : Key)
  | report (k : Key) (met : Bool)
  | grant (actor : Nat) (right : Right)
  deriving DecidableEq

abbrev World := List Fact
abbrev Chain := List Nat

/-- An empty chain has no authority. A delegate needs the grant at every hop. -/
def allows (w : World) (chain : Chain) (right : Right) : Bool :=
  !chain.isEmpty && chain.all fun actor => w.contains (.grant actor right)

def fixed : Fact → Bool
  | .member .. => false
  | _ => true

/-- Set equality ignores ordering and repeated descriptions. Membership
    may change at any depth, even if it forms cycles or has shared parts. -/
def Regroup (x y : World) : Prop := ∀ f, fixed f = true → (f ∈ x ↔ f ∈ y)

theorem edit (xs ys : World) (a b : Key) :
    Regroup (xs ++ ys) (xs ++ .member a b :: ys) := by
  intro f h
  have ne : f ≠ .member a b := by rintro rfl; contradiction
  simp [ne]

theorem Regroup.reverse {x y : World} (h : Regroup x y) : Regroup y x :=
  fun f keep => (h f keep).symm

theorem Regroup.compose {x y z : World} (a : Regroup x y) (b : Regroup y z) :
    Regroup x z := fun f keep => (a f keep).trans (b f keep)

theorem authority {x y : World} (change : Regroup x y) (c : Chain) (r : Right) :
    allows x c r = allows y c r := by
  have eq : (fun p => x.contains (.grant p r)) = (fun p => y.contains (.grant p r)) := by
    funext p
    simp [change (.grant p r) rfl]
  unfold allows
  rw [eq]

theorem eachGrant {w : World} {c : Chain} {r : Right} :
    allows w c r = true ↔ c ≠ [] ∧ ∀ p ∈ c, Fact.grant p r ∈ w := by
  simp [allows, List.all_eq_true]

def visible (w : World) (c : Chain) (k : Key) : Bool :=
  w.contains (.entry k) && allows w c (.see k)

def disclose (w : World) (c : Chain) : Fact → Bool
  | .entry k => visible w c k
  | .member a b => visible w c a && visible w c b && allows w c (.link a b)
  | .report k _ => visible w c k && allows w c (.inspect k)
  | .grant .. => false

def view (w : World) (c : Chain) : World := w.filter (disclose w c)
def Same (c : Chain) (x y : World) := ∀ f, f ∈ view x c ↔ f ∈ view y c

theorem disclosed (w : World) (c : Chain) (f : Fact) :
    f ∈ view w c ↔ f ∈ w ∧ disclose w c f = true := List.mem_filter

theorem edge {w : World} {c : Chain} {a b : Key}
    (seen : Fact.member a b ∈ view w c) :
    Fact.entry a ∈ view w c ∧ Fact.entry b ∈ view w c ∧
    ∀ p ∈ c, Fact.grant p (.link a b) ∈ w := by
  rw [disclosed] at seen
  simp only [disclose, Bool.and_eq_true] at seen
  have present (k : Key) (ok : visible w c k = true) : Fact.entry k ∈ view w c := by
    rw [disclosed]
    exact ⟨List.contains_iff_mem.mp (Bool.and_eq_true_iff.mp ok).1, ok⟩
  exact ⟨present _ seen.2.1.1, present _ seen.2.1.2, (eachGrant.mp seen.2.2).2⟩

theorem samePolicy {x y : World} (change : Regroup x y) (c : Chain) (f : Fact) :
    disclose x c f = disclose y c f := by
  have eq (k : Key) : visible x c k = visible y c k := by
    simp [visible, authority change, change (.entry k) rfl]
  cases f <;> simp only [disclose, eq, authority change]

/-- A change in public organization is observable. Precisely the permitted
    edges can make a difference. Hidden insertions and removals cannot. -/
theorem regroup_iff {x y : World} (change : Regroup x y) (c : Chain) :
    Same c x y ↔ ∀ a b, disclose x c (.member a b) = true →
      (Fact.member a b ∈ x ↔ Fact.member a b ∈ y) := by
  unfold Same
  simp only [disclosed, ← samePolicy change c]
  constructor
  · intro same a b ok
    simpa only [ok, and_true] using same (.member a b)
  · intro links f
    by_cases ok : disclose x c f = true
    · simp only [ok, and_true]
      cases f with
      | member a b => exact links a b ok
      | _ => exact change _ rfl
    · simp [ok]

/-- A private condition can change while all publicly released inputs stay
    the same. Membership and condition values are never used as grants. -/
theorem hiddenReport (w : World) (c : Chain) (k : Key)
    (blocked : allows w c (.inspect k) = false) (a b : Bool) :
    Same c (.report k a :: w) (.report k b :: w) := by
  have grant (v : Bool) (r : Right) : allows (.report k v :: w) c r = allows w c r := by
    simp [allows]
  have entry (v : Bool) (j : Key) : visible (.report k v :: w) c j = visible w c j := by
    simp [visible, grant]
  have eq (v : Bool) : disclose (.report k v :: w) c = disclose w c := by
    funext f
    cases f <;> simp only [disclose, entry, grant]
  intro f
  simp [view, eq, disclose, blocked]

/-- Adding the missing endpoint of a dangling link cannot reveal that
    endpoint, even if the link itself was granted. -/
theorem hiddenEntry (w : World) (c : Chain) (k : Key)
    (blocked : allows w c (.see k) = false) : Same c (.entry k :: w) w := by
  have grant (r : Right) : allows (.entry k :: w) c r = allows w c r := by
    simp [allows]
  have entry (j : Key) : visible (.entry k :: w) c j = visible w c j := by
    by_cases h : j = k
    · simp [visible, grant, h, blocked]
    · simp [visible, grant, h]
  have eq : disclose (.entry k :: w) c = disclose w c := by
    funext f
    cases f <;> simp only [disclose, entry, grant]
  intro f
  simp [view, eq, disclose, visible, blocked]

/- Compute reachability by admitting one possible intermediate at a time.
   Cycles have no special status. Every finite path has a proof below.
   The Rust experiment instead visits each reachable vertex once. -/
def direct (v : World) (a b : Key) : Bool :=
  v.contains (.entry a) && v.contains (.entry b) &&
    (decide (a = b) || v.contains (.member a b))

def vertices (v : World) : List Key :=
  (v.filterMap fun f => match f with | .entry k => some k | _ => none).eraseDups

def via (v : World) : List Key → Key → Key → Bool
  | [], a, b => direct v a b
  | k :: ks, a, b => via v ks a b || (via v ks a k && via v ks k b)

def reaches (v : World) := via v (vertices v)

inductive Path (v : World) : Key → Key → Prop where
  | one {a b} : direct v a b = true → Path v a b
  | join {a b d} : Path v a b → Path v b d → Path v a d

variable {v : World} {a b d : Key}

theorem Path.ends (p : Path v a b) : Fact.entry a ∈ v ∧ Fact.entry b ∈ v := by
  induction p with
  | one e =>
    simp [direct] at e
    exact e.1
  | join _ _ l r => exact ⟨l.1, r.2⟩

theorem sound {ks : List Key} (ok : via v ks a b = true) : Path v a b := by
  induction ks generalizing a b with
  | nil => exact .one ok
  | cons k ks ih =>
    simp only [via, Bool.or_eq_true, Bool.and_eq_true] at ok
    rcases ok with short | ⟨l,r⟩
    · exact ih short
    · exact .join (ih l) (ih r)

theorem joinVia {ks : List Key} (pivot : b ∈ ks)
    (l : via v ks a b = true) (r : via v ks b d = true) : via v ks a d = true := by
  induction ks generalizing a d with
  | nil => contradiction
  | cons k ks ih =>
    simp only [via, Bool.or_eq_true, Bool.and_eq_true] at l r ⊢
    rcases List.mem_cons.mp pivot with eq | inside
    · subst k
      exact .inr ⟨l.elim id And.left, r.elim id And.right⟩
    · rcases l with ab | ⟨ak,kb⟩ <;> rcases r with bd | ⟨bk,kd⟩
      · exact .inl (ih inside ab bd)
      · exact .inr ⟨ih inside ab bk, kd⟩
      · exact .inr ⟨ak, ih inside kb bd⟩
      · exact .inr ⟨ak, kd⟩

theorem exactPaths : reaches v a b = true ↔ Path v a b := by
  constructor
  · exact sound
  · intro p
    induction p with
    | one e =>
      unfold reaches
      induction vertices v with
      | nil => exact e
      | cons _ _ ih => exact Bool.or_eq_true_iff.mpr (.inl ih)
    | @join a k b left _ l r =>
      have pivot : k ∈ vertices v := by
        simp only [vertices, List.mem_eraseDups, List.mem_filterMap]
        exact ⟨.entry k, left.ends.2, rfl⟩
      exact joinVia pivot l r

theorem pathVisible {w : World} {c : Chain} (ok : reaches (view w c) a b = true) :
    visible w c a = true ∧ visible w c b = true := by
  obtain ⟨source, target⟩ := (exactPaths.mp ok).ends
  exact ⟨((disclosed _ _ _).mp source).2, ((disclosed _ _ _).mp target).2⟩

theorem Path.transfer {u : World} (same : ∀ f, f ∈ v ↔ f ∈ u)
    (p : Path v a b) : Path u a b := by
  induction p with
  | one e =>
    apply Path.one
    simpa [direct, same] using e
  | join _ _ l r => exact .join l r

theorem sameReach {x y : World} {c : Chain} (same : Same c x y) (s t : Key) :
    reaches (view x c) s t = reaches (view y c) s t := by
  apply Bool.eq_iff_iff.mpr
  rw [exactPaths, exactPaths]
  exact ⟨Path.transfer same, Path.transfer (fun f => (same f).symm)⟩

end Systems
