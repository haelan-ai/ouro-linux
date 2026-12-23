# stub

What the firmware boots: one signed file that carries the kernel and hands over to it.

## Why it is in the platform

It is the first link of the boot chain. Everything after it is trusted only because this was checked first, so nothing later can protect itself from it.

## Why this name

It is the firmware world's own word for a small boot program that carries a kernel.
