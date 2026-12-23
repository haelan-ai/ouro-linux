-- SPDX-License-Identifier: MPL-2.0

import Ring.Disclosure
open Systems
open Foundation (Key)

/- Three arbitrary keys. Enumerate all possible directed connections between
   distinct keys, every reader subset and eight authority profiles. Only
   the private test harness sees the raw graph and the authorization bits. -/
private def keys : List Key := [(0,1), (1,1), (2,1)]
private def edges : List (Key × Key) :=
  keys.flatMap fun a => (keys.filter (· != a)).map (a, ·)
private def mask {α : Type} (xs : List α) (keep : α → Bool) : Nat :=
  xs.foldr (fun x bits => 2 * bits + if keep x then 1 else 0) 0

private def readers (profile : Nat) : Chain :=
  if profile < 2 then [0] else if profile < 7 then [0,1] else []

private def grants (entries profile : Nat) : World :=
  let all := (keys.filter (fun k => entries.testBit k.1)).map Right.see ++
    edges.map (fun (a,b) => Right.link a b) ++
    [.operate (0,1), .inspect (2,1), .operate (2,1)]
  let held := all.filter fun r => !(profile == 0 && r == .operate (2,1))
  let limit := all.filter fun r => match profile with
    | 2 => r != .operate (2,1)
    | 3 => r != .inspect (2,1)
    | 4 => r != .link (1,1) (2,1)
    | 5 => r != .see (1,1)
    | 6 => r != .link (0,1) (2,1)
    | _ => true
  held.map (.grant 0 ·) ++ limit.map (.grant 1 ·)

def main : IO Unit := do
  IO.println "links\tentries\tprofile\treport\tvisible\tmemberships\tpositive\tnegative\toperable\trouted"
  for graph in List.range 64 do
    let links := edges.filterMap fun (a,b) =>
      if graph.testBit (edges.idxOf (a,b)) then some (Fact.member a b) else none
    for entries in List.range 8 do
      for profile in List.range 8 do
        let c := readers profile
        let base := keys.map Fact.entry ++ links ++ grants entries profile
        for report in [false, true] do
          let w := Fact.report (2,1) report :: base
          let ask := answer w c (0,1)
          let visible := mask keys fun k => ask (.entry k)
          let members := mask edges fun (a,b) => ask (.member a b)
          let positive := ask (.report (2,1) true)
          let negative := ask (.report (2,1) false)
          let can := mask keys fun k => allows w c (.operate k)
          let selected := mask keys (routed w c (0,1))
          let row := s!"{graph}\t{entries}\t{profile}\t{report}\t{visible}\t{members}"
          IO.println s!"{row}\t{positive}\t{negative}\t{can}\t{selected}"
