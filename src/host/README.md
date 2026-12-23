# Managing a node from another computer

Start with [the client library](client/README.md). Follow one operation
from selecting a node through reviewing a change and identifying the
outcome. Both a terminal and a desktop application can use this code.

The [terminal](../../../ouro-cli/README.md) owns command parsing. The
[client](client/src/lib.rs) owns Linux management operations. The
[filesystem writer](erofs/) builds read-only extension filesystems.
[The dependency check](../../docs/04-dependencies.md) keeps these tools
out of the programs that run on the node.
