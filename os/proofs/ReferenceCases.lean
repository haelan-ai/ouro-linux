-- SPDX-License-Identifier: MPL-2.0

import References
open References

def main (args : List String) : IO Unit := do
  let s : Subject := ⟨1, 2⟩
  let roles : List (String × Option Contract) :=
    [("absent", none), ("state", some ⟨s, .state, false⟩),
     ("excluded", some ⟨s, .excluded, false⟩), ("secret", some ⟨s, .secret, false⟩),
     ("intent", some ⟨s, .intent, false⟩), ("gate", some ⟨s, .state, true⟩)]
  let grants : List (String × Reach) :=
    [("all", .all), ("space", .space 1), ("kind", .kind s),
     ("sibling", .kind ⟨1, 3⟩), ("parent", .space 0), ("write", .none)]
  if args == ["dependencies"] then
    IO.println "catalog\tgrant\tdependency"
    for wire in [1, 2, 3, 4] do
      for (grant, r) in grants.drop 1 do
        let c : Contract := ⟨s, .state, false⟩
        IO.println (String.intercalate "\t" [toString wire, grant,
          toString (wants (grant != "write") r c)])
    return
  IO.println "catalog\trole\tgrant\tinput\tread\twait\tcopy\tblock"
  for wire in [1, 2, 3, 4] do
    let t : Target := ⟨wire, 8, 9⟩
    let inputs : List (String × Sample) :=
      [("value", ⟨t, 7, false⟩), ("mask", ⟨t, 7, true⟩),
       ("id", ⟨{t with id := 0}, 7, false⟩),
       ("field", ⟨{t with field := 0}, 7, false⟩),
       ("type", ⟨{t with wire := 0}, 7, false⟩)]
    for (role, c) in roles do
      let db := fun n => if n = wire then c else none
      for (grant, r) in grants do
        for (input, sample) in inputs do
          let copied := (resolve db r t sample).isSome
          IO.println (String.intercalate "\t" [toString wire, role, grant, input,
            toString (available c r), toString (available c r), toString copied,
            toString (blocks c true false)])
