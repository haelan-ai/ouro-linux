# api

The one way in from outside the machine.

## Why it is in the platform

Everyone who is not on the machine reaches it through here, so it decides who they are.

## Who can read an edit?

Imagine a person with permission to change a network link. Before signing
an edit they need to see the settings they are about to replace. The same
person might have no reason to see the settings in another namespace.

The API authenticates the caller. It replaces permission headers with the
grants from that session. For a program acting through a member, it sends
both the member's grant and the program's restriction. A local program
reaches the store directly, where its Unix identity selects its declaration.

Both paths meet in [the store](../store/src/server/operations.rs).
Every participant must be allowed to read the requested scope. A write
grant on a kind permits reading its exact namespace for editing. Reading
all namespaces requires global reach. The store checks the grant, selects
the settings and takes the masking rules together. The renderer receives
that snapshot. The masked document is also the parent of the signed edit.

## Which operations need a separate grant?

Reading logs and asking for a quote return data directly. Both appear in
the state program's [`serves` list](../service/declaration.yaml). A program
that declares an exact read of one of those answers must also be able to
reach the provider's socket. The provider gains no permission to write
records or report conditions in the corresponding namespace. Startup
checks that the declared responses match the handlers before serving.

| Operation | What the store checks |
| --- | --- |
| Read or follow logs | `r:node.Log` |
| Ask for a quote | `r:node.Attestation`. Two nodes need this read to appraise each other before membership. A program carried by a node still needs its own grant. |
| Stage an upgrade | `x:boot.Upgrade` outside install mode |
| Check or stage an install | The API's temporary listener holds its active install claim and config still reports why there are no saved settings in force. |

The service checks before handing work to a device. It checks local
delegation evidence again as a log stream or upload proceeds. Replacing a
grant ends the old call even if the new grant allows the same operation.
The API resolves remote membership at the start of each call. A remote
grant carries no live membership watch.

An install updates its progress as bytes arrive. Those updates belong to
the same claim. A new claim or a change to the saved configuration report
requires a new call. The installer still checks its prerequisites and
the release independently.
