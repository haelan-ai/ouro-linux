# What would change?

Two instructions could deliver water to the same tray. The controller
uses the applicable instruction with the highest priority. Today it
selects the morning schedule at priority 8. What would happen if we
added a hand watering instruction at priority 10?

[The comparison](../src/foundation/investigation/projection.rs) can
predict a change of selection if the instruction applies. The selected
instruction might still use the same blocked pipe. We need a measurement
at the tray to find out whether the water arrived.

## One addition

Supply the current winner and the proposed alternative for one subject
and occasion. Use the same ordering for both. Assume all existing entries
stay in place. A single known maximum suffices to compare an addition.
It cannot tell us what would win after removing that maximum.

| What we know | Prediction |
| --- | --- |
| The current winner or applicability of the addition is unknown | `Unknown` |
| The addition falls outside this question | `Retained` |
| Its rank is lower than the current maximum | `Retained` |
| Its rank equals the maximum | `Tie` |
| Its rank exceeds the maximum | `Added` |

`Retained` borrows the original value. `Added` borrows the proposed value.
The values can be equal even when a new entry wins. Keep the source of
the current selection and the assumptions of the prediction together.
The calculation has no store handle, grant, clock or callback.

A reader can compare several ideas against the same observations.
It can also propose a new explanation or ask for a measurement.
Applying a change still requires admission, and recovery still needs a
subsequent observation.

## Would the value change?

A new schedule using the blocked pipe can win without helping the tray.
Compare the property that matters here, the pipe. Call `project`, then
pass the current pipe and the prediction to `changes_value`. An unresolved
selection returns `None`.

## Check the result

`make check` exercises [every pair of byte priorities](../tests/projection.rs)
and checks the inputs after the comparison. The optional
[`make predictions`](#reproduce-the-extraction) extracts the
Rust function with Aeneas and checks the [Lean proof](../proofs/Extraction/Counterfactual.lean).

The proof covers missing inputs, applicability, both strict orderings and
ties. `provenance` ties any selected value to its input. `cannotCertify`
shows that if the same inputs admit both recovery and continued failure,
any yes-or-no answer based on the prediction alone is wrong in at least
one of those worlds.

`changesExactly` checks the two directions for a matching addition.
The comparison reports a change exactly when the rank increases and
the value differs, assuming the supplied equality operation compares
those values faithfully. `noHigher` excludes a definite change for any
rank at or below the current one. The tests cover all pairs of byte
ranks with both identical and distinct values.

The caller must obtain the right winner, establish applicability and
choose a valid ranking. The proof concerns the translated pure function.
It assumes the extraction is faithful and says nothing about which
instructions a physical controller received or executed.

## Reproduce the extraction

Set `AENEAS_HOME` to a prepared directory, or use
`target/aeneas-admission` inside `lib/`. The check needs the
following layout. It performs no installation.

| Directory | Required contents |
| --- | --- |
| `tools/` | [Aeneas nightly-2026.12.24-e70d34e](https://github.com/AeneasVerif/aeneas/releases/tag/nightly-2026.12.24-e70d34e) and Charon revision `bea3fcc27f625ee05ffe2a1acd1d761e8d2f32b9` |
| `rustup/` | Isolated rustup home containing Rust `nightly-2026-11-25` with `rustc-dev` for Charon |
| `lean/bin/` | Lean 4.36.0 with `leanchecker` |
| `backend/lib/lean/` | Compiled Aeneas Lean backend matching that distribution |
| `packages/*/.lake/build/lib/lean/` | Built dependencies at the revisions in `tools/backends/lean/lake-manifest.json`, including the Mathlib imports of the backend |

On Apple Silicon the distribution is `aeneas-macos-aarch64.tar.gz`.
Its Lean backend archive is under `tools/backends/lean/.lake/`.
Unpack that archive under `backend/`. Use the matching Lean release and
dependency cache for the backend. Run `make predictions AENEAS_HOME=/path/to/tools-root`
from `lib/`. The regular Lean 4.37.1 build never imports
these modules.
