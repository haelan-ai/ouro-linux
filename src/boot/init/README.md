# init

The first program. It starts every other program as its own user, confined, and restarts the ones that stop.

## How init knows which programs belong here

Suppose a node expects a program on an extension. The extension has yet
to mount. Should that program disappear from the node's list of writers?
If it did, another program could appear to have a claim on its records.
The same problem arises when a declaration goes missing. A directory
listing alone cannot tell us what *should* be there.

Two parties describe what belongs in the boot image. Each supplies a
list of declaration filenames and the SHA-256 of each file's exact bytes.

| Who approves the program | Where the list lives | What it covers |
| --- | --- | --- |
| The project at [build time](../../../tools/xtask/src/image.rs) | `/etc/node/programs.yaml` | Programs selected for the board, including extra roles and programs carried by the project's extensions |
| The organization at [stamp time](../../host/client/src/extension.rs) | `/etc/node/additions.yaml` | Accepted programs after the stamp assigns their users and extensions |

An organization can accept no additions. In that case it signs a list
with `count: 0`. A *missing* list gives no answer, so boot stops. That
distinction matters even if both the list and every added file disappear.

The project's release signature covers the first list. The organization's
boot signature covers the assembled image, including both lists. The
firmware measures the boot image. The inventory check assumes that boot
chain and the read-only root that init establishes before startup. A file
digest alone cannot tell us who approved the file.

```text
project list      organization list      files in /etc/plugins
     │                    │                        │
     └────────────┬───────┘                        │
              expected                           actual
                  └───────────────┬────────────────┘
                          Inventory::load
                                  │
                  ┌───────────────┼────────────────┐
                 init           state            boot
             who starts      who writes     who must be running
```

Start at [main](src/main.rs). Follow [`declarations`](src/admission.rs) into
[`Inventory::load`](../../machine/security/plugin/src/inventory.rs). Each
process that needs declarations checks the whole set once. Missing,
extra, unreadable or changed files invalidate the set. The parser sees
the bytes that passed the check. A second read cannot change what a
program was granted.

Only then does init prepare the identities and decide which programs
can start. A delayed mount leaves the writer's assignment intact. A
program found only on a mounted extension gets no assignment and never
starts. When [boot](../slots/src/main.rs) considers accepting an upgrade,
it can still tell which approved programs have yet to start.

## Why it is in the platform

Confinement is only as good as the program that applies it. Every other program runs inside the walls this one builds.

## Why this name

It is the long-standing name for the first program.
