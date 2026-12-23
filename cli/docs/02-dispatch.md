# Who receives the command?

Suppose the greenhouse team ships a program named `ouro-garden`. You put
it in a directory on your shell's search path and type the following.

```sh
ouro garden inspect "north bed"
```

The program receives two arguments, `inspect` and `north bed`. The CLI
passes those words directly to the program. The shell has already done
the work of keeping the two words in quotes together.

Now imagine another directory contains a program named `ouro-get`.
Should installing it change what happens when you read a record?

## Reserve the names people already use

Start at [`main`](../src/main.rs) and follow `run_if_other` into
[command dispatch](../src/others.rs).

```text
                    Command name
                          │
          Built-in command, alias or flag?
                    │             │
                   yes            no
                    │             │
                    │    First eligible program?
                    │        │             │
                    │       none          found
                    ▼        ▼             ▼
                   Local parser       Child process
```

Clap, the argument parser, adds its own `help` command while building the
parser. Ouro builds that list before deciding which names are available.
The same rule applies when listing commands, so `ouro-help` cannot take
over `ouro help` or supply the description of a built-in.

Discovery starts beside the executable, then follows `PATH` in order.
If the same name appears twice, the first eligible program wins.
The CLI passes its own location in `OURO`. It increments `OURO_DEPTH` on
each handoff and stops searching at a depth of two. This limits accidental
recursion among cooperating programs.

These are ordinary programs running on your computer. They inherit your
environment and can use the files you can read. Even asking for top-level
help can run a program with `--help` to get its description. Choose your
installation directory and search path accordingly. The node still
checks the authority behind any request it receives.

## Completing a word

While you type `ouro gar`, the CLI can suggest `garden`. Once you type a
space, the greenhouse program knows more about the next word. The shell
passes the words after a separator. Ouro replaces the two words naming
the command with one path and moves the cursor's word index left by one.

```text
Before    --  ouro  garden   inspect  "north bed"
After     --  /tools/ouro-garden      inspect  "north bed"
```

An empty last argument still counts. It means you started a new word.

## What the checks establish

Run `make compare` in `cli/`. Open
`target/proofs/dispatch.lean.tsv` and `target/proofs/dispatch.rust.tsv`.
Each row names the selected program, its depth, the index override and
the argument list. A dash in the program column means the local parser
kept the request.

The [Lean model](../proofs/Dispatch.lean) starts with the parser's
reserved names and an ordered list of eligible programs. It proves the
selection rule, the depth limit and what an ordinary invocation or a
completion request forwards. The [case generator](../proofs/Cases.lean)
and the Rust test `others::tests::dispatch_cases` compare 1,024 inputs.
The Rust side reads the program, arguments and environment overrides
from the actual planned child process before executing it.

The model takes discovery and the file system as inputs. A separate
[terminal test](../tests/terminal.rs) installs disposable programs and
checks the behavior of the built executable. On Unix a unit test also
checks that an argument can contain bytes outside UTF-8.
