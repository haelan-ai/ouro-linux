# Asking the network, changing nothing

`network.Offer.v1.check` asks what a DHCP server on a link would offer the
node, its address, router and name servers, without taking a lease:
nothing about the node changes. The network plugin owns it, and
describes it in what it publishes:

```sh
ouro get network.Offer.v1.check.schema
```

It needs the `probe` permission, since it puts packets on the wire.

## As a person

```sh
ouro apply offer.yaml
```

```sh
ouro get network.Offer.v1.result
```

The state says `phase=done`, then `server=`, `address=`, `router=`, a
`nameserver=` line each, and `seconds=`, the lease's length; or
`phase=failed` and `reason=`, such as no server answering on that link.
The store keeps both for five minutes.

The intent's schema describes its link parameter. A client can compare the offer with the configured address without changing the link.
