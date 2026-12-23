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
   The programs must run and the pinned extensions must mount. The
   controller measures a healthy interval for this particular request.
   A failed observation, a missing record or a change of trial restarts
   the interval. Before putting B first it checks the signed image on
   disk again, including any revocations received during the wait.
4. The result names that selection on commitment or rollback. If the
   firmware went straight back to A, there may be no trial record for B.
   A previous success on B cannot stand in for this attempt.

## What if the signing key changed?

The organization's Secure Boot certificate is called `db`. During a
rotation firmware can already hold its successor while the running
image still names the previous certificate. The [rotation command](../../../../ouro-cli/src/rotation.rs)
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

The [portable proof](../../../../ouro/proofs/Engine/Upgrade.lean) expresses the
agreement required between an approved composition, a delivery, a trial
and a later attestation. The host supplies the evidence. Testing the
firmware, storage and recovery paths remains necessary.
