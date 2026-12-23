# Reading the source

Start with [the first process](boot/init/src/main.rs). It prepares the
machine, checks the programs that belong on it, then starts and supervises
them. From there, follow one program. A useful first choice is
[the state service](state/service/src/main.rs). Every other program that
reads or changes records needs it.

```text
   boot ── starts ──► state service       node services       controllers
                           │                    │                  │
                           └──────────── records and requests ─────┘
                                                │
                                       contract with Ouro
                                                │
                                     Foundation, Ring, Engine
```

The arrows above follow work on a running machine. For imports between
Rust packages, read [the dependency rules](../docs/04-dependencies.md).

| Open | Question |
| --- | --- |
| [boot](boot/) | How does the machine arrive at a running set of programs? |
| [contract](contract/gateway.rs) | Which decisions does Linux share with every other user of Ouro? |
| [host](host/) | How can a person on another computer inspect this machine? |
| [inference](inference/) | Where does a model run when a program asks for a generation? |
| [machine](machine/) | What does the kernel or firmware let the program do? |
| [node](node/) | Which services speak for this node and its membership? |
| [state](state/) | What happens to a proposed change or a published observation? |
| [systems](systems/) | Where does a controller act on or observe a piece of the machine? |

Use the [source map](../docs/03-source.md) to find a specific library,
test or proof.
