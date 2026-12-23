# kernel

Reports what the kernel knows and what the image needs of it: processes, modules, why the last boot died, hardening.

## Why it is among the controllers

It only watches and reports. The kernel itself is platform; this program could be replaced without touching it.

## Why this name

It publishes the `kernel` records. It is not the kernel, and it is not the top-level `src/machine/kernel/` folder, which builds Linux.
