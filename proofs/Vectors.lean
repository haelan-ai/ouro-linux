-- SPDX-License-Identifier: MPL-2.0

import Allocation

/-! Differential inputs for the host. The Rust reader receives inputs
and expected answers, so it need not duplicate the generator. -/

open Foundation

def send (tag : String) (values : List Nat) : IO Unit :=
  IO.println (tag ++ " " ++ String.intercalate " " (values.map toString))

def budget (level : Nat) (costs : List Nat) : IO Unit := do
  let (accepted, left) := Foundation.take id level costs
  send "balance" ([level, accepted.length, left] ++ costs)
  -- Also run the complete admission path. Zero-unit rules are ineligible
  -- here, even though the underlying arithmetic accepts subtraction of zero.
  let rules := costs.zipIdx.map fun (units, i) =>
    Rule.mk i 2 3 units false 4
  let c : Contract := ⟨1, 2, 3, 4, 5, 2, rules⟩
  let requests := rules.map fun r => Request.mk 1 r ⟨4, 2, 5, 1, 6⟩
  let (chosen, balance) := admit c 3 level requests
  send "batch" ([level, balance, costs.length] ++ costs ++ chosen.map (·.rule.name))

def fields (r : Rule) : List Nat :=
  [r.name, r.target, r.operation, r.units, r.below.toNat, r.threshold]

def gate (mask now tick value : Nat) (below : Bool) : IO Unit := do
  let vary := fun i n => if mask.testBit i then n + 1 else n
  let r : Rule := ⟨7, vary 0 2, vary 1 3, if mask.testBit 2 then 0 else 1, below, 5⟩
  let approved := { r with threshold := vary 3 r.threshold }
  let c : Contract := ⟨1, 2, 3, 4, 5, 2, [approved]⟩
  let s : Sample := ⟨vary 4 4, vary 5 2, vary 6 5, tick, value⟩
  let q : Request := ⟨vary 7 1, r, s⟩
  let (accepted, left) := admit c now 1 [q]
  send "admission" ([accepted.length, left, now, c.caller, c.target, c.operation, c.writer,
    c.signal, c.maxAge] ++ fields approved ++ [q.caller] ++ fields r ++
    [s.writer, s.target, s.signal, s.tick, s.value])

def wire : Revision.Event → List Nat
  | .propose p r => [0, p] ++ fields r
  | .approve p g n r => [1, p, g, n] ++ fields r
  | .revoke p g => [2, p, g]
  | .request now q =>
    let s := q.sample
    [3, now, q.caller] ++ fields q.rule ++ [s.writer, s.target, s.signal, s.tick, s.value]

def history (mask units : Nat) : IO Unit := do
  let g : Revision.Grant := ⟨17, 9, 2, 3, 4, 5, 6, 2, 6⟩
  send "grant" [g.id, g.owner, g.caller, g.target, g.operation, g.writer, g.signal, g.maxAge, g.units]
  let vary := fun i n => if mask.testBit i then n + 1 else n
  let old : Rule := ⟨7, 3, 4, 2, true, 30⟩
  let r := {old with units := units, target := vary 0 3, operation := vary 1 4, threshold := 25}
  let q := fun r => Request.mk 2 r ⟨5, 3, 6, 1, 15⟩
  let events : List Revision.Event := [
    .propose 2 old, .approve 9 17 1 old, .request 1 (q old),
    .propose (vary 2 2) r, .request 1 (q r),
    .approve (if mask.testBit 3 then 2 else 9) (vary 4 17) (vary 5 2)
      {r with threshold := vary 6 r.threshold},
    .request 2 (q r), .request 2 (q old), .approve 9 17 2 r, .request 3 (q r),
    .propose 2 old, .approve 9 17 1 old, .revoke (vary 7 9) 17,
    .request 3 (q r), .approve 9 17 3 old, .request 3 (q old),
    .revoke 9 17, .propose 2 r, .approve 9 17 4 r, .request 3 (q r)]
  let mut s := Revision.initial g
  for e in events do
    let (next, accepted) := Revision.step g s e
    let status := if s.revoked then 3 else match e with
      | .propose .. => if next.serial > s.serial then 0 else 3
      | .approve .. => if s.pending.isSome && next.pending.isNone then 1 else 3
      | .revoke .. => if next.revoked then 2 else 3
      | .request .. => if accepted.isEmpty then 5 else 4
    send "revision" ([status, next.left, next.serial, next.active.isSome.toNat] ++ wire e)
    s := next

def poolHistory (mask capacity : Nat) : IO Unit := do
  let a : Revision.Grant := ⟨17, 9, 2, 3, 4, 5, 6, 2, 6⟩
  let b := {a with id := 18, owner := 10, target := 8, writer := 11}
  let describe := fun (g : Revision.Grant) =>
    [g.id, g.owner, g.caller, g.target, g.operation, g.writer, g.signal, g.maxAge, g.units]
  send "pool" ([capacity] ++ describe a ++ describe b)
  let left := Rule.mk 7 a.target 4 2 true 30
  let right := {left with target := b.target, units := 4}
  let revised := {right with units := 1}
  let ask := fun (g : Revision.Grant) (r : Rule) =>
    Revision.Event.request 2 ⟨g.caller, r, ⟨g.writer, g.target, g.signal, 1, 10⟩⟩
  let events : List (Revision.Grant × Revision.Event) := [
    (a, .propose a.caller left), (b, .propose b.caller right),
    (a, .approve a.owner a.id 1 left),
    (b, .approve (if mask.testBit 0 then a.owner else b.owner) b.id 1 right),
    (a, ask a left), (b, ask (if mask.testBit 1 then a else b) right),
    (if mask.testBit 2 then a else b, ask b right),
    (b, .propose b.caller revised), (b, ask b revised),
    (b, .approve b.owner (if mask.testBit 3 then a.id else b.id) 2 revised),
    (b, ask b revised), (a, .revoke (if mask.testBit 4 then b.owner else a.owner) a.id),
    (a, ask a left), (b, ask b revised), (b, ask b revised),
    (b, .revoke b.owner b.id), (b, ask b revised),
    ({a with id := 19}, ask a left)]
  let mut s : Allocation.Ledger := { left := capacity }
  for input in events do
    let next := Allocation.route [a, b] s input
    send "route" ([input.1.id, next.left, next.log.length - s.log.length] ++ wire input.2)
    s := next

def main : IO Unit := do
  for mask in [:32] do
    for capacity in [0, 1, 2, 5, 6, 7, 12, 2^64 - 1] do
      poolHistory mask capacity
  for lo in [1:11] do
    for hi in [lo:11] do
      for dose in [:11] do
        for ok in [true, false] do
          let bounds := Allocation.update (lo, hi) dose ok
          send "feedback" [lo, hi, dose, ok.toNat, bounds.1, bounds.2]
  for a in [1:11] do
    for b in [1:11] do
      for budget in [0, 1, 10, 99, 100, 101, 2^64 - 1] do
        let t := budget / (a+b)
        let p := Allocation.demand (a,b) t
        send "duration" [a, b, budget, t, p.1, p.2]
  let top := 2^64 - 1
  for level in [0, 1, 2, 3, 4, 5, 6, top] do
    budget level []
    for a in [0, 1, 2, 3, top] do
      budget level [a]
      for b in [0, 1, 2, 3, top] do
        budget level [a, b]
        for c in [0, 1, 2, 3, top] do
          budget level [a, b, c]
          for d in [0, 1, 2, 3, top] do
            budget level [a, b, c, d]
  for mask in [:256] do
    for tick in [0, 1, 3, 4, top] do
      for value in [4, 5, 6] do
        for below in [true, false] do
          gate mask 3 tick value below
  gate 0 top (top - 2) 4 true
  gate 0 top (top - 3) 6 false
  for mask in [:256] do
    for units in [0, 1, 6, 7] do
      history mask units
