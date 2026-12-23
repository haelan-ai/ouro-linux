# Stage by day, upgrade in the window

You can transfer and verify a release while the node is running. The
maintenance window can then begin with the request to try it.

```sh
ouro stage target/stamped/release.tar
ouro get boot.Staged.v1.state/default
```

Boot writes the release to the idle slot. Check the report for an error
before proceeding. On success, `slot` tells you where the release was
written. Three fields identify what you can ask the node to try.

| Staging report | Field in [upgrade.yaml](upgrade.yaml) | What it identifies |
| --- | --- | --- |
| `image` | `release` | The base image approved by the project |
| `measurement` | `measurement` | The image the organization stamped, including its choice of extensions |
| `transfer` | `transfer` | This particular upload, even if someone later sends identical bytes |

Copy all three values from the same report into `upgrade.yaml` when you
review the stage. Keep the document for the maintenance window. Sending
it requires the `x:boot.Upgrade` permission.

```sh
ouro apply upgrade.yaml
```

If another upload has replaced the one you reviewed, boot refuses the
trial. Look up the reason in `boot.Upgrade.v1.result/<id>` using the ID
returned by the request. A request with only `release` has a broader
meaning. It allows the node to select a matching base image, including
one it can fetch from another member.

## Choosing at the start of the window

If you want the release staged **when the window begins**, the CLI can
read the current report, request that exact selection and follow the
reboot for you.

```sh
ouro upgrade
```

The node tries the selected slot once. Before committing, boot checks
the trial's identity and the firmware measurement. The extensions must
mount, their programs must start and the node must keep running for ten
seconds. If the trial fails, the previous slot remains committed. The
node records who requested the trial and publishes its outcome in
`boot.Upgrade.v1.result/<id>`.
