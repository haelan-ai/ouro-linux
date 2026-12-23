-- SPDX-License-Identifier: MPL-2.0

/-! Names: how far a grant reaches. -/

/-! ## Piece 21: a grant never reaches too far

The protocol's `names` (`src/contract/names.rs`) reads a type name such as
`network.Link.v1.state`: the namespace (`network`), then the kind
(`Link`, the first word starting uppercase), then its version and
facets. A permission's reach is a namespace (`network`) or one kind
(`network.Link`). The store lets a permission act on a type when its
reach is the type's namespace or the type's kind (`pki::may`).

Here a name is its list of dot-separated words. Each function below is
the Rust one, word for word in behavior. Not modeled: splitting a string
at its dots, and secrets (a secret is reached only by naming its kind,
which is narrower still). -/

namespace Names

abbrev Name := List String

def upper (w : String) : Bool := w.front.isUpper
def lower (w : String) : Bool := w.front.isLower

/-- The position, counted from `i`, of the first kind word or `*`. -/
def findKind : Nat → Name → Option Nat
  | _, [] => none
  | i, w :: ws => if upper w || w == "*" then some i else findKind (i + 1) ws

/-- `names::split`: before and from the kind. A namespace's own schema
(`network.schema`) has no kind; an old flat name splits at its first dot. -/
def split (n : Name) : Name × Name :=
  match (match n with | [] => none | _ :: ws => findKind 1 ws) with
  | some i => (n.take i, n.drop i)
  | none =>
    if n.length ≥ 2 && n.getLast? == some "schema" then (n.dropLast, ["schema"])
    else (n.take 1, n.drop 1)

/-- `names::namespace`. -/
def namespaceOf (n : Name) : Name := (split n).1

/-- `names::qualified_kind`: the namespace and the kind. -/
def qualifiedKind (n : Name) : Name :=
  if (split n).2.length ≥ 2 then (split n).1 ++ (split n).2.take 1 else n

/-- `names::scope`: the exact namespace a reach names. -/
def scope (r : Name) : Name :=
  match r.getLast? with
  | some k => if r.length ≥ 2 && upper k then r.dropLast else r
  | none => r

def isNamespace (r : Name) : Bool := !r.isEmpty && r.all lower

/-- The reach part of `pki::may` for a reach that names something. -/
def reaches (r t : Name) : Bool := r == namespaceOf t || r == qualifiedKind t

/-! ### Examples, checked -/

theorem examples :
    reaches ["network"] ["network", "Link", "v1", "state"] = true ∧
    reaches ["network"] ["network", "tools", "Link", "v1", "state"] = false ∧
    reaches ["net"] ["network", "Link", "v1", "state"] = false ∧
    reaches ["network", "Link"] ["network", "Link", "v1", "schema"] = true ∧
    reaches ["network", "Link"] ["network", "Route", "v1", "state"] = false := by
  decide +kernel

/-! ### The rule, for every well-formed type

A type is well formed when it is a namespace (one or more lowercase
words), then a kind (an uppercase word), then anything. -/

theorem lower_not_upper {w : String} (h : lower w = true) : upper w = false := by
  simp only [lower, upper, Char.isLower, Char.isUpper, Bool.and_eq_true,
    decide_eq_true_eq] at h ⊢
  rcases h with ⟨h1, _⟩
  simp only [decide_eq_false_iff_not]
  rintro ⟨_, h4⟩
  have a := UInt32.le_iff_toNat_le.mp h1
  have b := UInt32.le_iff_toNat_le.mp h4
  simp at a b
  omega

theorem lower_not_star {w : String} (h : lower w = true) : (w == "*") = false := by
  cases hw : w == "*"
  · rfl
  · simp only [beq_iff_eq] at hw
    subst hw
    exact absurd h (by decide)

theorem findKind_wf (as : Name) (i : Nat) (K : String) (rest : Name)
    (hl : as.all lower = true) (hK : upper K = true) :
    findKind i (as ++ K :: rest) = some (i + as.length) := by
  induction as generalizing i with
  | nil => simp [findKind, hK]
  | cons a as ih =>
    simp only [List.all_cons, Bool.and_eq_true] at hl
    simp only [List.cons_append, findKind, lower_not_upper hl.1, lower_not_star hl.1,
      Bool.or_false, Bool.false_eq_true, ite_false, List.length_cons]
    rw [ih (i + 1) hl.2]
    congr 1
    omega

theorem split_wf {ns : Name} {K : String} {rest : Name}
    (hns : isNamespace ns = true) (hK : upper K = true) :
    split (ns ++ K :: rest) = (ns, K :: rest) := by
  simp only [isNamespace, Bool.and_eq_true, Bool.not_eq_true', List.isEmpty_eq_false_iff] at hns
  obtain ⟨hne, hl⟩ := hns
  cases ns with
  | nil => exact absurd rfl hne
  | cons a as =>
    simp only [List.all_cons, Bool.and_eq_true] at hl
    simp only [split, List.cons_append, findKind_wf as 1 K rest hl.2 hK]
    have : 1 + as.length = (a :: as).length := by simp; omega
    rw [this, ← List.cons_append]
    simp

theorem namespaceOf_wf {ns : Name} {K : String} {rest : Name}
    (hns : isNamespace ns = true) (hK : upper K = true) :
    namespaceOf (ns ++ K :: rest) = ns := by
  simp [namespaceOf, split_wf hns hK]

theorem qualifiedKind_wf {ns : Name} {K : String} {rest : Name}
    (hns : isNamespace ns = true) (hK : upper K = true) :
    qualifiedKind (ns ++ K :: rest) = ns ++ [K] := by
  unfold qualifiedKind
  rw [split_wf hns hK]
  cases rest with
  | nil => simp
  | cons x xs => simp

theorem scope_namespace {ns : Name} (hns : isNamespace ns = true) : scope ns = ns := by
  simp only [isNamespace, Bool.and_eq_true, Bool.not_eq_true', List.isEmpty_eq_false_iff,
    List.all_eq_true] at hns
  obtain ⟨hne, hl⟩ := hns
  unfold scope
  cases hlast : ns.getLast? with
  | none => rfl
  | some k =>
    have hk : k ∈ ns := List.mem_of_getLast? hlast
    simp [lower_not_upper (hl k hk)]

theorem scope_kind {ns : Name} {K : String} (hns : isNamespace ns = true)
    (hK : upper K = true) : scope (ns ++ [K]) = ns := by
  simp only [isNamespace, Bool.and_eq_true, Bool.not_eq_true',
    List.isEmpty_eq_false_iff] at hns
  have hne := hns.1
  unfold scope
  simp [List.getLast?_append, hK, hne]

/-- THE RULE. A reach reaches a well-formed type exactly when it is the
type's own namespace, or the type's own kind. Never a namespace inside it
(`network.tools`), around it, or one that only starts the same
(`net`), never another kind. -/
theorem reaches_iff {ns : Name} {K : String} {rest : Name}
    (hns : isNamespace ns = true) (hK : upper K = true) (r : Name) :
    reaches r (ns ++ K :: rest) = true ↔ r = ns ∨ r = ns ++ [K] := by
  simp [reaches, namespaceOf_wf hns hK, qualifiedKind_wf hns hK]

/-- So whatever a reach reaches is in its own scope, exactly. -/
theorem reach_stays_in_scope {ns : Name} {K : String} {rest : Name}
    (hns : isNamespace ns = true) (hK : upper K = true) (r : Name)
    (h : reaches r (ns ++ K :: rest) = true) :
    namespaceOf (ns ++ K :: rest) = scope r := by
  rw [namespaceOf_wf hns hK]
  rcases (reaches_iff hns hK r).mp h with rfl | rfl
  · exact (scope_namespace hns).symm
  · exact (scope_kind hns hK).symm

/-! ### Handing a permission on never adds power

A permission: its letters (`r`, `w`, `x`) and its reach (none reaches
every type but secrets). `grants` is `pki::may` for state and config;
`covers` is `pki::covers`, which decides whether a narrower permission
may be handed on (delegation, an agent's document). -/

structure Perm where
  letters : List Char
  reach   : Option Name

/-- `pki::may` (not secrets). A `w` also reads the config of its scope. -/
def grants (p : Perm) (letter : Char) (t : Name) (config : Bool) : Bool :=
  (p.letters.contains letter &&
    (match p.reach with | none => true | some r => reaches r t)) ||
  (letter == 'r' && config && p.letters.contains 'w' &&
    (match p.reach with | none => true | some r => scope r == namespaceOf t))

/-- `pki::covers`: `wide` holds all of `narrow`. -/
def covers (wide narrow : Perm) : Bool :=
  (match wide.reach, narrow.reach with
   | none, _ => true
   | some _, none => false
   | some a, some b => b == a || scope b == a) &&
  narrow.letters.all (wide.letters.contains ·)

/-- Whatever a covered permission grants on a well-formed type, the
permission covering it grants too. -/
theorem covers_never_adds {wide narrow : Perm} {ns : Name} {K : String} {rest : Name}
    (hns : isNamespace ns = true) (hK : upper K = true)
    (hc : covers wide narrow = true) (letter : Char) (config : Bool)
    (hg : grants narrow letter (ns ++ K :: rest) config = true) :
    grants wide letter (ns ++ K :: rest) config = true := by
  simp only [covers, Bool.and_eq_true, List.all_eq_true] at hc
  obtain ⟨hreach, hletters⟩ := hc
  have hl : ∀ c, narrow.letters.contains c = true → wide.letters.contains c = true := by
    intro c hc'
    simp only [List.contains_iff_mem] at hc' ⊢
    simpa using hletters c hc'
  simp only [grants, Bool.or_eq_true, Bool.and_eq_true, beq_iff_eq] at hg ⊢
  rcases hg with ⟨hlet, hr⟩ | ⟨⟨⟨hrl, hconf⟩, hw⟩, hs⟩
  · left
    refine ⟨hl _ hlet, ?_⟩
    cases hwr : wide.reach with
    | none => rfl
    | some a =>
      cases hnr : narrow.reach with
      | none => simp [hwr, hnr] at hreach
      | some b =>
        simp only [hwr, hnr, Bool.or_eq_true, beq_iff_eq] at hreach
        simp only [hnr] at hr
        rcases (reaches_iff hns hK b).mp hr with rfl | rfl
        · rcases hreach with rfl | h
          · exact hr
          · rw [scope_namespace hns] at h; subst h; exact hr
        · rcases hreach with rfl | h
          · exact hr
          · rw [scope_kind hns hK] at h; subst h
            exact (reaches_iff hns hK _).mpr (.inl rfl)
  · right
    refine ⟨⟨⟨hrl, hconf⟩, hl _ hw⟩, ?_⟩
    cases hwr : wide.reach with
    | none => rfl
    | some a =>
      cases hnr : narrow.reach with
      | none => simp [hwr, hnr] at hreach
      | some b =>
        simp only [hwr, hnr, Bool.or_eq_true, beq_iff_eq] at hreach
        simp only [hnr, beq_iff_eq] at hs
        simp only [beq_iff_eq]
        rw [namespaceOf_wf hns hK] at hs ⊢
        rcases hreach with rfl | h
        · exact hs
        · subst h; rw [hs]; exact scope_namespace hns

/-! ### What Lean found

Two places where the code reaches further than its own words say. Both
were also run against the Rust (`names.rs` with the reach part of
`pki::may`) and gave the same answers. -/

/-- 1. Names with no kind word. A namespace's own schema
(`network.schema`) and an old flat name (`network.link.state`) have no
uppercase word, so their "kind" is all lowercase, and a reach naming a
deeper namespace (`network.schema`, `network.link`) equals it: it reaches
a record whose namespace is `network`, outside its scope. -/
theorem finding_no_kind_word :
    reaches ["network", "schema"] ["network", "schema"] = true ∧
    namespaceOf ["network", "schema"] = ["network"] ∧
    scope ["network", "schema"] = ["network", "schema"] ∧
    reaches ["network", "link"] ["network", "link", "state"] = true ∧
    namespaceOf ["network", "link", "state"] = ["network"] := by
  decide +kernel

/-- 2. `w` on one kind reads the config of the whole namespace. The
comment on `pki::may` says "a `w` that reaches a namespace also reads
its config"; the code takes the reach's scope, so `w:network.Link` also
reads `network.Route`'s config. Perhaps meant (an edit is made against
the namespace's config), but wider than the words. -/
theorem finding_kind_write_reads_namespace_config :
    grants ⟨['w'], some ["network", "Link"]⟩ 'r' ["network", "Route", "v1"] true = true ∧
    grants ⟨['w'], some ["network", "Link"]⟩ 'r' ["network", "Route", "v1"] false = false := by
  decide +kernel

end Names
