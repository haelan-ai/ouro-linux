# Working in this repository

Ouro Linux and what comes with it: five projects, each with its own Cargo workspace, lockfile and Makefile.

| Folder | What it is | Builds on |
| --- | --- | --- |
| `lib/` | Ouro, the portable library: the Foundation, the Ring and the Engine | Rust's `std` alone |
| `os/` | Ouro Linux, the operating system | `lib/` |
| `cli/` | `ouro`, the command-line client | `os/` |
| `gui/` | The desktop app | `os/` |
| `mcp/` | `ouro-mcp`, the MCP server that reads records and changes nothing | `lib/`, and `os/` to read from a node |

- Read `os/AGENTS.md` before you change anything. Its rules for the code (dependencies, names, American English, size, the six rules) hold in every folder. `gui/AGENTS.md` adds the app's own.
- Nothing in `lib/` or `os/` depends on `cli/`, `gui/` or `mcp/`. `make -C os layers` checks it.
- Run a project's tasks in its folder, such as `make -C os unit-test`. `make check` here checks every project, and every change must pass it. `make release` here builds every file a release holds, through the OS's and the app's own `release`, then signs and notarizes the Mac's. An agent builds it unsigned, with `APPLICATION_SIGNING_IDENTITY=`: signing and notarizing are a person's.
- What the projects share is here, once: the product's names in `.cargo/config.toml`, the Rust version in `rust-toolchain.toml`, what a release's builds need in `release.mk`, and what never goes in the repository in `.gitignore`.
