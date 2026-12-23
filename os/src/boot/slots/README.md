# Boot

A machine has two places for a boot image, called slots A and B. Suppose
A works today. We can write a new image to B while keeping A first in
the firmware's boot order. Asking the firmware to try B **once** gives
us a way back even if B never starts a single program.

## Which image did we ask for?

Two organizations can start with the same project release and include
different programs. Even one organization can choose two different sets
of permissions. Knowing the project release alone cannot tell us which
choice the machine received.

| Field | Question it answers |
| --- | --- |
| `image` | Which base image did the project sign? |
| `measurement` | Which composition did the organization sign for firmware to measure? |
| `transfer` | Which delivery of those bytes finished? |
| `slot` | Where did the node write them? |
| `trial` | Which boot and upgrade request asked to try that delivery? |

The first four form a selection. The upgrade action calls the base image
`release`. On the staging report `release` is the human-readable label.

## Follow one upgrade

1. [Staging](src/staging.rs) receives a complete delivery. [Trust](../../node/trust/src/main.rs)
   checks the project signature, revocation status and organization stamp
   against the same bytes. Boot protects the partitions in use, writes the
   others and checks what it reads back. It publishes a slot marker last.
   A refusal names the transfer even if an older image is still staged.
2. [Upgrade](src/upgrade.rs) accepts an exact request naming the base,
   measurement and transfer. A cluster may instead specify a base for
   each member. [Fetch](src/fetch.rs) can obtain a missing release from
   one slot on another member. Both paths record the actual selection
   before asking firmware to try it.
3. [The controller](src/main.rs) joins the marker to that persisted
   request after reboot. It checks the selected bytes again and compares
   the [firmware measurement](src/measured.rs) with the selection.
   The programs must run and the pinned extensions must mount. The API
   reports `api/connected` after binding its listener, setting up TLS
   and reading the store over its management channel. Boot declares
   that wait and reads `api.Condition` without gaining access to grants.
   The controller requires that observation alongside complete recovery. It measures
   a healthy interval for this particular request.
   A failed observation, a missing record or a change of trial restarts
   the interval. Before putting B first it checks the signed image on
   disk again, including any revocations received during the wait.
4. The result names that selection on commitment or rollback. If the
   firmware went straight back to A, there may be no trial record for B.
   A previous success on B cannot stand in for this attempt.

## What survives a failed trial?

While B is running once and A is first in the firmware order, B may
restore A's saved records. It cannot replace them with its working
state. The [state writer](../../state/config/src/bin/config/history/trial.rs)
can carry the original snapshot forward with a diagnosis for that exact
attempt. A new configuration submission must wait for commitment.
Boot requires complete configuration replay and store recovery, then
reads back the new firmware order before reporting B as committed.

With two installed images, a missing order cannot justify choosing A.
A boot through an unrelated entry requires evidence that the measured
fallback matches the selected image. See [what falling back restores](../../../docs/02-building.md#what-does-falling-back-restore)
for the limits of the guarantee.

## What if the signing key changed?

The organization's Secure Boot certificate is called `db`. During a
rotation firmware can already hold its successor while the running
image still names the previous certificate. The [rotation command](../../../../cli/src/rotation.rs)
and [trust service](../../node/trust/src/secureboot.rs) share [one representation](../../machine/security/release/src/secureboot.rs)
of the two certificates in order. For a changed signer, the service
requires that exact enrollment, Secure Boot enforcement and unchanged
organization and project roots. A certificate supplied by the incoming
image alone cannot establish this change. Firmware still decides whether
the executable may start.

A trial lacking the expected TPM measurement cannot commit. Treat an
upgrade from a system without this evidence as unsupported. Releases
need a signed stamp and a matching project manifest. Rebuild any
pre-release archives missing that evidence.

The [portable proof](../../../../lib/proofs/Engine/Upgrade.lean) expresses the
agreement required between an approved composition, a delivery, a trial
and a later attestation. The host supplies the evidence. Testing the
firmware, storage and recovery paths remains necessary.
