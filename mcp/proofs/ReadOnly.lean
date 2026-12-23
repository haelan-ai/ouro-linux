-- SPDX-License-Identifier: MPL-2.0

/- Model the boundary after JSON decoding. Argument validation belongs to
   each tool. A call can supply a question but never a new binding. -/
namespace ReadOnly

inductive Backend where
  | archive | node
  deriving DecidableEq

inductive Read where
  | describe | listRecords | listTypes | navigate | record | retained | recall | search
  deriving DecidableEq

def Read.name : Read → String
  | .describe => "describe"
  | .listRecords => "list_records"
  | .listTypes => "list_types"
  | .navigate => "navigate"
  | .record => "read_record"
  | .retained => "read_retained"
  | .recall => "recall"
  | .search => "search_records"

def tools : Backend → List Read
  | .archive => [.listTypes, .record, .recall, .search]
  | .node => [.describe, .listRecords, .listTypes, .navigate, .record, .retained, .recall, .search]

structure Binding where
  backend : Backend
  source : String
  principal : String
  deriving DecidableEq

inductive Phase where
  | initial | waiting | ready
  deriving DecidableEq

inductive Event where
  | initialize | initialized | call (name : String) (valid : Bool) | other

structure Session where
  binding : Binding
  phase : Phase

def advance (s : Session) (e : Event) : Session :=
  match s.phase, e with
  | .initial, .initialize => { s with phase := .waiting }
  | .waiting, .initialized => { s with phase := .ready }
  | _, _ => s

def issue (s : Session) (e : Event) : Option (Binding × Read) :=
  match e with
  | .call name true =>
    if s.phase = .ready then
      ((tools s.binding.backend).find? (fun r => r.name == name)).map (s.binding, ·)
    else none
  | _ => none

theorem fixedSource (s : Session) (events : List Event) :
    (events.foldl advance s).binding = s.binding := by
  induction events generalizing s with
  | nil => rfl
  | cons e es ih =>
    rw [List.foldl_cons, ih]
    unfold advance
    split <;> rfl

theorem initialSilence (s : Session) (e : Event) (h : s.phase ≠ .ready) :
    issue s e = none := by
  cases e with
  | call n valid => cases valid <;> simp [issue, h]
  | _ => rfl

theorem noUnknownRead (s : Session) (name : String)
    (h : name ∉ (tools s.binding.backend).map Read.name) :
    issue s (.call name true) = none := by
  simp [List.mem_map] at h
  simp [issue]
  exact fun _ => h

theorem authorizedSurface (s : Session) (e : Event) (b : Binding) (r : Read)
    (h : issue s e = some (b, r)) :
    b = s.binding ∧ s.phase = .ready ∧ r ∈ tools b.backend ∧ e = .call r.name true := by
  cases e with
  | call n valid =>
    cases valid with
    | false => contradiction
    | true =>
      simp only [issue] at h
      split at h
      · rename_i ready
        obtain ⟨v, found, eq⟩ := Option.map_eq_some_iff.mp h
        cases eq
        have foundName := List.find?_some found
        have same : r.name = n := eq_of_beq foundName
        exact ⟨rfl, ready, List.mem_of_find?_eq_some found, by rw [same]⟩
      · contradiction
  | _ => contradiction

-- The allowlist is both sufficient and necessary for a decoded, valid
-- call after a successful handshake. A reader that denied every call
-- would fail this property.
theorem reachable (b : Binding) (r : Read) (h : r ∈ tools b.backend) :
    let ready := [Event.initialize, .initialized].foldl advance ⟨b, .initial⟩
    issue ready (.call r.name true) = some (b, r) := by
  obtain ⟨backend, source, principal⟩ := b
  cases backend <;> cases r <;> first | rfl | simp [tools] at h

-- A node can change the selected model between requests. No decoded
-- event can supply a provider, switch backend or change the reader.
theorem recallBinding (s : Session) (events : List Event) (b : Binding)
    (h : issue (events.foldl advance s) (.call "recall" true) = some (b, .recall)) :
    b = s.binding := by
  let final := events.foldl advance s
  have eq : b = final.binding := by
    change issue final (.call "recall" true) = _ at h
    simp only [issue] at h
    split at h
    · obtain ⟨_, _, pair⟩ := Option.map_eq_some_iff.mp h
      exact (congrArg Prod.fst pair).symm
    · contradiction
  exact eq.trans (fixedSource s events)

-- A search location carries identity, never the contents or a grant.
-- A fresh read checks the scoped address and either the live version
-- or the full identity of the retained value.
inductive Revision where
  | live (version : Nat)
  | retained (change : Nat) (digest part : String) (setAside : Bool)
  deriving DecidableEq

structure Location where
  key : String
  revision : Revision
  deriving DecidableEq

def disclose (wanted : Location) (now : Option (Location × String)) : Option String :=
  match now with
  | none => none
  | some (seen, body) => if wanted = seen then some body else none

theorem freshSource (wanted : Location) (now : Option (Location × String)) (body : String) :
    disclose wanted now = some body ↔ now = some (wanted, body) := by
  cases now with
  | none => simp [disclose]
  | some pair =>
    obtain ⟨seen, value⟩ := pair
    by_cases h : wanted = seen
    · simp [disclose, h]
    · simp [disclose, h, Ne.symm h]

theorem stale (wanted seen : Location) (v : String) (h : wanted ≠ seen) :
    disclose wanted (some (seen, v)) = none := by simp [disclose, h]

theorem revoked (wanted : Location) : disclose wanted none = none := rfl

end ReadOnly
