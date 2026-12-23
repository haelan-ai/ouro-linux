# trust

The TPM's one user once the machine is up, and the checks on signed releases, config and evidence.

## Why it is in the platform

Every other program takes its word for what is genuine. If it were wrong, nothing else on the machine could find out.

## Where the line is a judgment

It is not the only place a signature is checked. Client certificates are checked by `api`, and a peer's vouch by the cluster.
