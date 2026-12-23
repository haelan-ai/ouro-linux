# The sunflower hotel

At nine o'clock on Tuesday morning, a bee with a suitcase checked into a sunflower.

“Which room?” asked the bee.

“All of them,” said the sunflower.

This was exactly the sort of thing that happened when you let a flower run a hotel.

By lunchtime the bee had visited six hundred rooms. Each one had a little yellow door and a complimentary drop of nectar. On the way out she signed the guest book six hundred times.

The sunflower called the bellhop.

“How many guests did we have today?”

“Six hundred,” said the bellhop.

“One,” said the bee.

The bellhop looked at the book. The bee looked at the bellhop. Somewhere between them, an entire branch of mathematics put on its slippers and came downstairs.

## A small repair to the guest book

The bellhop crossed out *Guests* and wrote *Visits*.

```text
                 THE SUNFLOWER HOTEL

          Visits                           600
          Guests                             ?
```

“You know there's at least one,” said the bee.

So he put down *at least one*. It was the first improvement to the hotel that had cost absolutely nothing.

If you were writing the guest book in Rust, you might start here.

```rust
use config::foundation::{Category, library, standard};

library! { pub HOTEL in "garden" {
    VISITS: "visits", 1, Category::Unit,
        "Entries in the guest book, including return visits",
        [standard::COUNT.key];
}}
```

A visit is something we can count. The bellhop still has to tell us what counts as a visit. Nothing about the number six hundred could have told us that.

## The busiest second in the history of the hotel

At one o'clock the book showed 600 visits. Two seconds later it showed 630.

“Fifteen visits a second,” said the bellhop, who had been reading ahead.

“On average,” said the bee.

At that moment the book was full. The sunflower handed him a new one. On the first page he wrote the number 1.

“Good heavens,” he said. “Six hundred and twenty-nine visits have just gone out the front door.”

The bee took away his pencil.

```text
     Book        Time        Visits      Visits per second
     A           1:00:00        600             ?
     A           1:00:02        630            15
     B           1:00:04          1             ?
     B           1:00:06          1             0
```

Spend a moment with those last two lines. What did the bellhop know at six seconds past one that he didn't know at four?

He'd seen the *same book* twice.

## An unfortunate incident involving a nap

The bellhop fell asleep. When he woke up, there was a note on his desk.

> Please tell me whether anyone came in while I was out.  
> — The sunflower

He looked at the book. It was still on 1.

Now it's your turn. Can you answer the sunflower?

It depends on who was holding the pencil.

---

[A network interface keeps a book too.](../../systems/network/README.md) In the code, the first reading after a gap has no rate. A second valid reading can establish a measured zero. The program can check for missed samples and a decreasing count. A book replaced between readings with a larger count can escape those checks. That's a limitation worth remembering the next time a graph looks particularly reassuring.
