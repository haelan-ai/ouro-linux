-- SPDX-License-Identifier: MPL-2.0

/- Audit the compiled environment, including private declarations and generated helpers.
   Load each root separately because the comparison programs each have a main. -/
module
import Lean
import all Lean.Util.CollectAxioms

open Lean

private def allowed : List Name := [`propext, `Classical.choice, `Quot.sound]

private def audit (root : Name) (env : Environment) : IO Unit := do
  let some idx := env.header.moduleNames.idxOf? root
    | throw <| IO.userError s!"missing module {root}"
  let decls := env.header.moduleData[idx]!.constants.qsort fun a b => Name.lt a.name b.name
  -- Use the pinned Lean collector with one cache for the module. Recompute dependencies
  -- from kernel terms, even for imports, instead of trusting cached axiom lists.
  let dependencies := CollectAxioms.runM (env.setExporting false) do
    decls.mapM fun d => CollectAxioms.collectAndGet (fun _ _ => none) d.name
  for d in decls, axioms in dependencies do
    if let .axiomInfo _ := d then
      throw <| IO.userError s!"{root} declares the axiom {d.name}"
    for dep in axioms do
      unless allowed.contains dep do
        throw <| IO.userError s!"{root} / {d.name} depends on {dep}"
    if d.isTheorem then
      IO.println s!"{root}\t{d.name}\t{String.intercalate "," (axioms.toList.map toString)}"

-- No references to the environment escape the scope of withImportModules.
public unsafe def main (args : List String) : IO Unit := do
  initSearchPath (← findSysroot)
  if args.isEmpty then throw <| IO.userError "specify at least one module"
  IO.println "module\ttheorem\taxioms"
  for arg in args do
    let root := arg.toName
    withImportModules #[{module := root}] {} (audit root)
