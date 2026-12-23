# From source to a running program

The [Makefile](Makefile) names the tasks you can run. Follow a target
into [the Rust dispatcher](xtask/src/main.rs). Each match arm takes you
to the code responsible for that part of the build.

## Which executable goes in the image?

Consider the program that processes configuration. A developer can find
its [declaration](../src/state/config/declaration.yaml) beside the
[code](../src/state/config/src/bin/config/main.rs). The program on
the node is called `config`. Its [library](../src/state/config/Cargo.toml)
and its [executable](../src/state/service/Cargo.toml) belong to different
Cargo packages. Which one should the builder ask for?

1. [Discovery](xtask/src/wants.rs) reads Cargo's description of the
   workspace. A declaration belongs to a package. For a program in
   the base image, the installed filename must agree with the declared
   program. Exactly one package must build that executable.
2. [Image construction](xtask/src/image.rs) requests the named binary
   from its owner. Here the package is `state` and the binary is `config`.
   A file left in the build directory from yesterday cannot answer the
   question of whether today's source still defines the program.
3. In the same file, `program_files` collects declarations and additional
   roles for the selected board. `initramfs` packs the filesystem.
   [The kernel builder](xtask/src/kernel.rs) checks the requirements
   from the board and its programs.
4. Follow [init's admission step](../src/boot/init/src/admission.rs)
   to see how a running machine checks the inventory before starting
   programs. [The state service](../src/state/service/src/bootstrap.rs)
   checks the inventory before it serves records.

[The proof](../proofs/README.md#which-package-supplies-a-program)
explains why two targets can come from one package and why two possible
packages for the same target prevent selection.

## Where do the tests run?

`make scenarios` lists the scenarios without starting a guest.
[The runner](xtask/src/scenarios.rs) selects scenarios and prepares
their machines. [The lab](../tests/lab/src/lib.rs) supplies firmware,
QEMU, disks and the means to observe each guest.
[Fixtures](../tests/fixtures/) are programs that run inside a test machine.

For example, follow an [upgrade](xtask/src/scenarios/releases.rs)
to the [expected console output](xtask/src/scenarios/expectations.rs).
A console check can observe a shutdown even after the API has gone away.
[Builder tests](xtask/src/tests.rs) exercise selection and assertions on
the development computer.

For the distinction between a test program and a dependency of the
distribution, see [the build rules](../docs/04-dependencies.md).
