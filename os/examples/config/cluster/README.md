# A cluster that checks itself

Each member attests every other one and publishes a result for each: affirming, warning, contraindicated, or none. One found contraindicated is quarantined.

1. Stamp the release with your organization's node CA and config CA (`ouro release stamp`), and install each node from it.
2. Connect to each node once with `ouro get`, and read its attestation key from the trust badge, or from `~/.ouro/known_nodes`.
3. Put each node's name, API address and key in `members.yaml`, in place of the placeholders.
4. Apply the same file, signed, to every member:

   ```sh
   for node in 10.0.0.11 10.0.0.12 10.0.0.13; do
     ouro --node $node:50000 apply --signer target/admin.signer.pki members.yaml
   done
   ```

5. Read what each node concluded:

   ```sh
   ouro get cluster.Member.v1.state
   ```

- The cluster's rule `signed` refuses members on a node that doesn't take only signed config, and `distinct` refuses two members with one key.
- A node finds itself in the list by its own key, and checks the others every minute, and every ten seconds while one doesn't answer.
- Quarantine is each node's own, and holds until the member's document changes.
- The integration test's `cluster` scenario runs two nodes this way.

Explained in the Node book's Attestation chapter, and Autonomic computing's Immunity chapter, in the project's documentation.
