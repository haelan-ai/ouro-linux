# Where Ouro began

Ouro grew out of work on an operating system. When a machine stops doing its job, one of the first questions an operations engineer asks is *what changed?*

We wanted the machine to be able to answer. Then we wanted it to investigate a failure, try a repair, and learn from the result. At what point could we leave it to do that on its own?

To see how far that question could take us, we imagined a ship on its way to another star. The crew might have minutes to respond to a problem its designers had never imagined. A reply from Earth would take years.

W. Ross Ashby asked a question in [*Design for a Brain*](https://www.ashby.info/Ashby%20-%20Design%20for%20a%20Brain%20-%20The%20Origin%20of%20Adaptive%20Behavior.pdf) that stayed with us. How can the parts of a machine learn to work better together when what counts as better for any one part depends on what the others do?

Give the ship a greenhouse. Its pump keeps the plants watered despite a leak. It draws from the crew’s drinking water. How long do we want it to keep succeeding?

## Where does a packet count belong?

The conversation with Codex that gave Ouro its shape started with a much smaller problem. We had 167 types of records in the operating system and wanted to organize them into a tree.

If you’re fixing a network connection, you want to see everything about that connection. If you’re building a dashboard, you might want to see everything the machine can measure. Where do you put the number of packets received?

We drew the tree both ways. Then we tried grouping the records by what the operating system could enforce. Suddenly we needed far fewer distinctions.

Think of a packet counter and a water meter. We need to know exactly what each one counts to make sense of a reading. The same rule can decide who may publish one.

**Could we keep both answers?**

Suppose each part could describe what its records mean and how the system should handle them. A person could explore those descriptions from either direction. A program could use them to check a request. An AI agent could use them to reason about a failure.

Then we turned the question back on the operating system. Could it use that same language to describe itself? What would govern a change to the language?

## The Human Abstraction Layer

An early idea behind Ouro was that the best model for an operating system might be a human being. We take in evidence, imagine possibilities, act, and reconsider what we thought we knew. We can even question the purpose we set out to serve.

In an operating system, a hardware abstraction layer gives software a way to work with the machine beneath it. We wondered about the other end of that relationship. How does a person tell a machine what matters to them? How can the machine show them what became of that intention?

We called that idea the **Human Abstraction Layer**.

```text
           Humanity
      Purpose · Judgment
            ↓   ↑
         Intelligence
    Reasoning · Adaptation
            ↓   ↑
        ┌───────────┐
        │ The Ring  │
        │ Six rules │
        └───────────┘
            ↓   ↑
  ┌───────────────────────┐
  │    The Foundation     │
  │ Identity · Meaning    │
  │ Behavior · Authority  │
  │ Relationships · Proof │
  └───────────────────────┘
            ↓   ↑
           Machine
```

Read down from what someone cares about to an action a machine can take. Read back up. What did the machine do in your name? What did it observe afterward? Would you still give it the same instructions?

## What do we want our time back for?

Your daughter is coming home on Friday. You put sunflowers on the kitchen table for her.

Suppose you could leave a machine in charge of keeping water in the vase. In the morning you come downstairs. The vase is full. The flowers look beautiful.

Then you find out the machine refilled the vase twelve times overnight.

**How much do you trust the vase now?**

You may have more confidence that the machine can keep the vase full and less confidence that the vase can hold water on its own. In Ouro, [evidence is a relationship](26-evidence.md#separate-the-statements) between an observation and a claim.

There’s something else worth noticing. The better the machine gets at keeping the water level steady, the easier it is to miss a leak.

Now suppose Friday comes. The vase is full and the sunflowers have wilted.

What did we ask the machine to do? What did we want to happen? And why did it matter that the flowers were there on Friday?

You wanted her to know you were glad she was home. You knew that before you picked the flowers. How much of it does a machine need to understand to help you?

An agent might notice the twelve refills, suspect a leak, and propose a way to test its explanation. It might even discover a better way to look after the flowers. How much more authority should it acquire by making that discovery?

**None.**

An observation doesn't become a judgment simply because it was measured. An intelligent proposal doesn't become authorized simply because it is convincing. A human desire doesn't become reality simply because it was expressed.

Those distinctions gave us [four questions](00-purpose.md#four-questions). *What is? What could be? What ought to be? What may be done?*

The Foundation gives us a common language for asking them. The Ring governs how we act on the answers. That leaves room for the precision of mathematics, the adaptability of intelligence and the irreducibly human responsibility of deciding what matters.

## How can a system help improve itself?

Ouro takes its name from the ouroboros, the serpent that eats its own tail. The [Foundation](../src/foundation/mod.rs) describes the [Ring](../src/ring/mod.rs). The Ring governs the Foundation through [six rules](01-architecture.md#the-six-rules-in-the-code). Even the definitions we use to describe a change pass through the rules already in force.

What might it mean for a system like this to learn? Imagine a controller that finds a better way to care for the flowers. It could express the proposed change in the same language that describes its own behavior. A person could examine the evidence, question the explanation, and sign a revised proposal. The system would have helped design its own successor.

That possibility helped motivate Ouro. The Rust library provides the language and the checks. The host supplies the controller and decides how people review proposals.

## Could all six rules hold and the wrong tray get watered?

Yes. Give a greenhouse controller two valves and tell it to water the tray on the left. Now cross the hoses. In the [Lean model](../proofs/Ring/Purpose.lean), the controller makes the same authorized decision and leaves exactly the same history in both greenhouses. Only one waters the intended tray.

No amount of reasoning over that history can tell the two greenhouses apart. [Where would you put the next instrument?](27-purpose.md)

Now go back to the sunflowers. We could measure the water in the vase perfectly and still lose the flowers. We chose the water level as a way to tell how they were doing. **Who questions that choice when every check is passing?**

## What we get back

Haelan’s name comes from the Old English [*hǽlan*](https://bosworthtoller.com/17885), to heal or make whole. Our hope is that we can use AI to give ourselves time to heal, to create, to be with our children, and to follow the questions that stay with us.

We can describe a purpose precisely enough for a machine to act on it and still be mistaken about what someone needs. We can even ask it to do something wrong. A proof that the machine did exactly what we asked leaves us with a question only we can answer. Should we have asked?

What would it take to express compassion or love in zeros and ones? We may never have a complete answer. Yet those are among the reasons we want a machine’s help in the first place.

Suppose the machine gives you back an hour on Friday. You meet your daughter at the station and walk home together.

We can measure the hour. How would we measure what it meant to her that you were there?

Perhaps the machine can look after the water without ever knowing the answer.
