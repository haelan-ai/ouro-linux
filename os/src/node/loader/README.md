# loader

The one program allowed to attach probes to the kernel. It attaches each program's probes for it.

## Why it is in the platform

A probe sees inside the kernel. Keeping that power in one small program is what lets every other program go without it.
