# Boot and installation

There are two decisions to follow. Which image should the machine boot?
Once it boots, which programs may it run?

[Installation](install/) writes the initial system. The [slot controller](slots/)
manages the boot choices across an upgrade. The [firmware entry point](stub/)
starts the selected kernel. The kernel starts [init](init/src/main.rs).

Read the four steps in `main` in order. Open [admission](init/src/admission.rs)
to see where measurement begins and where init checks the complete inventory.
Follow [program setup](init/src/program.rs) into [supervision](init/src/supervision.rs).
An extension may become available after boot. Its presence alone gives
init no reason to run a program. [Init's guide](init/README.md) explains why.
