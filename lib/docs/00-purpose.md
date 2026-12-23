# What would you trust a system to do for you?

Think of something you spend time checking on. What would it take for you to trust someone else to look after it?

Write down what you’d like them to take care of in one sentence. Use the words you’d use with someone who knows you well.

Suppose we’re doing this together. Here’s what I write.

> I’d like to have dinner with my family without being interrupted.

I’d like to put my phone down and be where I am.

Now imagine you’re building a system to take care of that for me. What would you have it do the next time my phone rings?

Take a moment to decide.

## One more thing

One of my daughters is out tonight. She may need a ride home.

Did your answer change?

I’d want that call to come through. The reason I wanted a quiet dinner in the first place was to be there for my family.

If you know me, you might have allowed for that call from the beginning. You brought something to my request that I left out of it.

A system could silence every call, count the interruptions at the end of the evening, and report a perfect result. I could spend that same evening wondering why my daughter hadn’t called.

**How do we give a system enough understanding to help us, and enough authority to do its job, while keeping those two things separate?**

That’s the problem we’re exploring with Ouro.

We’ll use the word **system** for a group of parts that work together toward a purpose. In this example we might bring together a clock, a list of people who can reach me during dinner and the part of my phone that decides whether to ring. The purpose is the reason we chose those particular parts.

Change the purpose and we might put the very same parts to work in a different way. Suppose I’m on call tonight. Now I’m counting on that phone to wake me up.

## Four questions

Let’s take that one incoming call apart.

**What is?** My phone reports an incoming call from a number I’ve saved under my daughter’s name. That’s evidence about who’s calling. I still don’t know why.

**What could be?** We could let the phone ring, silence it, or send a reply asking whether she needs a ride. You may have thought of another possibility.

**What ought to be?** I want to give the people at the table my attention. I also want my daughter to be able to reach me. I’d like her call to come through.

**What may be done?** Suppose I’ve allowed the system to silence calls during dinner and to leave calls from certain numbers alone. Have I given it permission to send a message in my name?

You can have a very good reason to send that message and still have to ask me first.

Go back to the sentence you wrote. Try answering those four questions for it. Wherever you get stuck, write down what’s missing. Would another observation help? Does someone have to make a choice? Has anyone given you permission to act?

Those gaps call for different responses. Taking another measurement won’t tell you what matters to me. Permission to send a message won’t tell you why my daughter called.

Why these four? [Try hiding one answer at a time](27-purpose.md).
Two valves and a single dose of water give us a way to test the choice.

## What happened?

At the end of dinner, the phone has been quiet for an hour. Did the system do its job?

Maybe nobody called. Maybe the system silenced three calls. Maybe the phone lost service just as we sat down.

If you wanted to tell those evenings apart, what would you need to keep?

You might keep the instructions I gave, the calls the phone reported, the decisions the system made and what happened afterward. If it lost service, you’d want to know when it stopped being able to tell you about incoming calls. And you’d want to decide who could see that history. A list of callers can be a very personal thing.

In Ouro we call each description we keep a **record**. A record can describe something we observed, something we want, a permission we gave, or a decision we made. Keeping those descriptions distinct lets us ask how one led to another.

It also gives us a way to reconsider an earlier decision. Tomorrow I might change which calls I want to receive. I’d still like to be able to explain what happened tonight.

## Describing the thing doing the work

So far we’ve been describing a small part of my world. We can turn the same questions around and ask them about the system looking after it.

What can it observe? Who gave it permission to act? Which rules did it follow? What would it take to change those rules?

Imagine finding this entry in the history after dinner.

> At 6:15 the phone silenced a call from the number saved under my daughter’s name.

I’d want to see the list the phone used at 6:15. Was her number on it? Did the phone have access to the list? Which instruction told it what to do if it couldn’t read the list?

The list, the instruction and the part of the phone that followed it are all things we can describe. We can keep those descriptions as records too. Now we can follow a decision from the call that prompted it into the system that made it.

There’s a limit to what a description can do. Imagine an instruction arriving that says, “From now on, let me send messages on your behalf.” We need a way to express that request, a rule about who may approve it and something that actually checks for approval. The request can’t approve itself.

Ouro gives names to these ideas.

- The **Foundation** is the language a system uses to describe itself, its surroundings and the relationships between them.
- The **Ring** is the set of laws governing how that system may change.
- The **Engine** is the machinery that checks a proposed change, applies it if allowed and records the decision.

This applies even to a proposed change in how the system describes itself. The rules already in force govern whether that change is allowed. And we can use the same language to describe those rules.

**The Foundation describes the Ring. The Ring governs the Foundation.**

Here’s where you can put that idea to work. The phone was a thought experiment. The next system is one you can run.

## Try it in the greenhouse

Two rooms share a water valve. You’ve been asked to look after the sunflowers in one room. The soil is dry. Opening the valve will also water the orchids in the other room.

What would you want to know before opening it? What would you need permission to do?

From `lib/`, run `make greenhouse` with the [tools listed in the README](../README.md). The greenhouse is a simulation. Look for the visitor’s view and the gardener’s view. They’re standing in the same greenhouse. Why do they see different things?

Keep reading until you reach [the note about the orchid tray](06-lifecycle.md). The visitor sees the location disappear. What could have happened? It’s the same question we asked about the quiet phone.

Then look at the first part of the output again. Before Ouro tells you anything about the plants, it tells you about itself.

[How Ouro describes itself](01-architecture.md) follows both descriptions through the same language.
