# What did I agree to run?

Imagine two nodes on the same release. One runs a network monitor. The
other also runs a program that can change network settings. The project
can give both nodes the same version number and the same base image. A
person deciding whether to run that second program needs more information.

A **composition** is the base image, the organization's additions and the
keys the node will trust. A **stamp** is the organization's signed record
of that choice. It names the project image, the additions and the
measurement expected when the firmware starts the image.

| Question | Evidence |
| --- | --- |
| Which base did the project approve? | The project signs a manifest containing the release hash. That hash excludes the space reserved for the organization's choices. |
| Which programs did the organization add? | The signed boot image carries program declarations. The stamp lists added extensions and their files. |
| What should the firmware measure? | The stamp includes the Authenticode digest. It covers the additions and trust anchors inside the boot image. |
| Did this node boot it? | Answering that requires a fresh measurement from the node. The release file gives us only the expectation. |

## Follow one decision

Start at [the command](../../../../../../ouro-cli/src/commands/release.rs) and follow `stamp` into
[the signing interface](composition.rs).

1. **Prepare.** Check the organization's signed list of certificate
   fingerprints. It assigns each key a role. Check the project signature
   and each extension's contents, including the program declarations
   covered by its signature. [Composition](../extension.rs) assigns users,
   checks permissions and conflicts, and writes the resulting declarations
   into the image. Calculate the expected measurement from those bytes.
2. **Review.** The command borrows the proposed stamp and program
   declarations from `Prepared`. A person sees the grants that would go
   into this image. `--yes` makes this decision automatically. A release
   adding no programs needs no prompt. Declining ends the operation.
3. **Sign.** Accepting moves the same composition into `Approved`. Its
   `sign` method consumes it. There is nowhere to pass a replacement
   program or a different release. The signer checks the trust anchors
   again and checks that its private key matches the certificate already
   in the image. It signs the boot image and the stamp with that key.

The certificate used for Secure Boot is called `db`. Several certificates
can have the same issuer during rotation. Preparing a successor leaves the
current choice in effect. Promoting the successor changes that choice. If
it happens during review, prepare and review the release again. An older
image may still boot on firmware that retains the old certificate. To
install or stage it under the new choice, stamp the generic release again.

## What survives a file transfer?

The file contains signed evidence. The Rust value that carried approval
stays with the process that signed it. [Installation](../install.rs) and
[upgrade](../upgrade.rs) both check the evidence again. They compare the
name, base hash, expected measurement, embedded trust anchors, program
inventories and extension hash trees. The firmware independently verifies
the EFI signature before execution.

Rust prevents a caller from constructing `Approved` directly or reusing
it. [Tests](composition_tests.rs) exercise changes that only become
visible while the program runs, such as rotating a key during review.
Neither check establishes that a person understood a grant. The
organization must protect its root, signing keys and local trust records.
Someone holding those keys can sign bytes outside this interface.
