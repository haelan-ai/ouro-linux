# Where did this value appear?

A gardener remembers a note that said “check the lower tray”. They have
forgotten which room it concerned. A literal search can find the field
even if no record links the room to the note.

```rust
use ouro::client::search::{Query, Scope};

let query = Query {
    namespace: Some("garden".into()),
    field: Some("note".into()),
    text: Some("lower tray".into()),
    scope: Scope::Both,
    ..Query::default()
};
let first = ring.search(&query, 0, 20).expect("valid query and page");
```

Read the [query and collector](../src/client/search.rs) and the
[Ring's two sources](../src/ring/history.rs) together. A live value comes
from the reader's view. A prior value passes the same tests as navigation
history, including the address-specific history grant and today's field
and link grants. A removed record can have readable history. Refusals
and events that retained no value contribute no scalar.

## What matches

The namespace, full type and ID are exact address filters. The field is
a name or a path such as `/parts/0/note`. Escape a tilde as `~0` and a
slash as `~1`. A bare field name can select elements of a list. An exact
value and a literal phrase must both match the same scalar. Text is
case-sensitive UTF-8 with no stemming, normalization, regular expressions
or interpretation of punctuation. An empty exact value is allowed.
Omit unused filters. Only an exact value may be empty.
Each filter is limited to 4,096 bytes.

A document indexes triples of bytes for each field. If any required bit
is clear the literal cannot occur. Collisions are harmless because a
literal comparison determines every hit. Short literals use the same
comparison directly. A field contributes its first matching byte offset.
A name-only query enumerates disclosed scalar locations.

Live rows precede history. The portable Ring visits each population in
address order, newest entry first within an address. It reports the
address-local live revision only when tracking is allowed. A historical
entry number is a position in that address's disclosed navigation history
at the same snapshot. Use the same immutable Ring when following it.

Pages hold 1 to 128 locations. Skip counts matches. The collector
observes one more match before offering a continuation. A fresh view can
change the meaning of an offset. Start again after a mutation or grant
change if completeness matters.

## What a result establishes

A match names a source and field. It has no operation for certifying
a finding. Read the original under current authority before citing
it. A text occurrence can neither create a link nor establish which of
two statements governs a decision. Only the model interprets the evidence.

The [Lean model](../proofs/Client/Search.lean) treats disclosure and the
literal predicate as inputs. It proves that the same disclosed stream
gives the same page and continuation, that inserting a hidden row has
no effect, and that each returned location comes from a disclosed row
satisfying the query. It checks history denial, masking, the page bound,
lookahead and the even generation guard used by a concurrent host.
These are specification proofs. The Rust tests exercise the concrete
matcher and permissions, including revocation between pages.
