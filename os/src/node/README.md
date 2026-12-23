# Services on a node

Follow a question about the machine itself. Can it prove what booted?
[Trust](trust/) has access to the TPM. The [console](console/) can present
what the node knows. The [loader](loader/) handles probes. These programs
have different declarations because they need different access.

When a machine participates in a cluster, follow [membership](cluster/members/),
[the carrier](cluster/carrier/), [holdings](cluster/holdings/) and
[chunks](cluster/chunks/). Find each program's contract in its declaration.

For the controller that reports running programs and combines their
conditions, open [the node controller](../systems/node/). For a specific
service, including [tee](tee/), see [the source map](../../docs/03-source.md#node-services).
