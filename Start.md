# How do you configure a machine you can't talk to yet?

You want to give a machine its network configuration. To get that configuration onto the machine, you'd really like to have a network.

Now what?

You can follow this whole example without a Jetson. You can put both documents in one YAML file. Imagine a lab with an Ethernet interface called `eth0`, a DHCP server and a time server you can reach by name.

```yaml
api:
  namespace: network
  kind: Link
  version: v1
  facet: configuration
spec:
  name: eth0
  up: true
  dhcp: true
---
api:
  namespace: time
  kind: Sync
  version: v1
  facet: configuration
spec:
  servers:
    - time.cloudflare.com
```

That answers what you want the machine to do. It leaves out my favorite part. **What happened before you gave it the file?**

## The first boot

The signed image already carries programs, their declarations and enough information to start them. [Init](src/boot/init/src/main.rs) starts the [record store](src/state/service/declaration.yaml) early. Now programs have somewhere to say what they've discovered.

The [configuration program](src/state/config/src/bin/config/main.rs) looks for saved configuration. Suppose this is a fresh disk. It publishes a record called `config.Saved.v1.state/default` explaining why no configuration is in effect.

That sounds like a lot of trouble to say “I didn't find anything.”

Imagine the configuration program hadn't finished looking. If you were the network controller, how would you tell those two situations apart?

```text
No answer yet                       Wait for the answer.
No configuration in effect          Use install settings if no link was specified.
Configuration in effect             Follow the accepted documents.
```

The [network controller](src/systems/network/src/main.rs) waits for positive evidence before it uses the built-in [install settings](src/systems/network/src/settings.rs). It brings up loopback and tries DHCP on links with a usable hardware address. Getting a lease still depends on the network around it.

And if you ask why the controller brought up that link, the link's state points back to the configuration program's record. The temporary settings never become your saved configuration.

This is the ordinary network controller. It's already using the store, checking its inputs and recording a cause before you've written a line of YAML.

## What changes when you apply the file?

The `---` separates two documents. It doesn't tell the clock when to start.

The [intake](src/state/config/src/lib.rs) takes the documents together and asks the owner of each namespace to judge its part. If either refuses, you get reasons and neither change goes into effect. If both accept, the intake records the configuration together. The controllers then work to make it true. An accepted document can't plug in an Ethernet cable.

On a later boot, the configuration program submits saved configuration through the same intake. A machine can also arrive with signed first configuration.

## What does a clock depend on?

If I give the clock a time server by name, it needs to be able to resolve that name. Here's the relevant part of the [time program's declaration](src/systems/time/declaration.yaml).

```yaml
wait:
  - network/resolvable
```

Replace the program that supplies that condition. As long as the new producer satisfies the same contract and has the necessary grants, the clock can keep asking the same question.

Now give it an IP address. It can ask that server without waiting for name resolution. You can see the distinction in the [time controller](src/systems/time/src/main.rs).

So yes, there are dependencies. The clock describes the condition it needs. It doesn't have to know the identity of the program that makes that condition true. Some relationships, including access to the store, are explicit in the declaration too.

## What would I see on a running node?

On a node you can reach with the appropriate read grants, try these.

```sh
ouro get config.Saved.v1.state/default
ouro get network.Link.v1.configuration/eth0
ouro get network.Link.v1.state/eth0
ouro get time.Sync.v1.state
```

Try the first three in install mode and you may find a link with an address and no configuration document for that link. Now you know how to explain it.

The [Foundation](src/contract/foundation/README.md) is the vocabulary the pieces share. The **Ring** is the six rules they live by. A controller is one kind of participant. A generator can simply report what it sees. The store admits changes. Each has a different job.

Even the definitions have definitions. With permission, ask the node for `ouro get foundation.Definition.v1.definition`. Reading a rule there won't let you change the code that enforces it. There's a small starting point in the measured program, just as there was a starting point for the network.

## Where to go next

* [The sunflower hotel](src/contract/foundation/Story.md) takes the same question outside of computers.
* [Follow a packet count](src/systems/network/README.md) from a Linux interface through the Foundation to a graph.
* [The proof guide](proofs/Review.md) explains what we've established in small models and where the evidence ends.
* W. Ross Ashby's [An Introduction to Cybernetics](https://ashby.info/Ashby-Introduction-to-Cybernetics.pdf#page=104) is an influence on this work. Start with chapters 10 and 11. What can a regulator do about a distinction it can't observe?
* If you've worked with Kubernetes, its [introduction to controllers](https://kubernetes.io/docs/concepts/architecture/controller/) gives you a familiar place to start thinking about the gap between what you want and what you have.
