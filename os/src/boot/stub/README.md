# stub

What the firmware boots: one signed file that carries the kernel and hands over to it.

## How the build picks up changes

`cargo xtask kernel` and the board builds give Cargo the path and SHA-256
of the kernel and, when present, the device tree. Cargo can then detect
changed bytes even when the build preserves timestamps. Each image keeps
its own stub build directory beside `generic.efi`. The release uses the
source commit time for the PE timestamp and omits the path-dependent
debug identifier so the same inputs produce the same image elsewhere.

Building the crate alone leaves both payloads empty for checks. If you
set `STUB_KERNEL` or `STUB_DEVICETREE` directly, supply the matching
`STUB_KERNEL_SHA256` or `STUB_DEVICETREE_SHA256` on every build.

## Why it is in the platform

It is the first link of the boot chain. Everything after it is trusted only because this was checked first, so nothing later can protect itself from it.

## Why this name

It is the firmware world's own word for a small boot program that carries a kernel.
