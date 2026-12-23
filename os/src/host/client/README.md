# Managing a node from another computer

Suppose you prepare a configuration change in the desktop app and inspect
its outcome from a terminal. Both tools need to agree about the machine,
your identity and the change that actually took place. Those decisions
also matter when a program runs without a screen.

The **host** is the computer running the client. A **node** is a machine
it manages. An **organization** supplies credentials and identifies the
releases it trusts. This library gives clients a common way to use that
information. Importing it gives a program no credentials of its own.

## Follow one operation

Start with [the public modules](src/lib.rs). Then pick a question.

| Question | Start here | Follow it to |
| --- | --- | --- |
| Which installation did I select? | [Nodes](src/nodes.rs) | [The connection](../../state/store/src/client/connection.rs) |
| Is this still the change I reviewed? | [Review](src/history/review.rs) | [The submission](../../state/store/src/client/submission.rs) |
| What would a program's proposal change? | [Proposal](src/proposal.rs) | [The fields that name it](../../state/config/src/edit.rs) |
| Which answer belongs to my request? | [Tracking](src/requests.rs) | [Outcomes](../../../../lib/docs/22-outcomes.md) |
| What will the machine run? | [Composition](src/stamp/01-composition.md) | [The completed trial](src/upgrade/pin.rs) |

The [terminal](../../../../cli/README.md) parses arguments, reads keys
and draws the console. The desktop owns its own windows. Both can use
the operations above. The node still checks the caller's rights. Follow
[a submission on the node](../../state/service/README.md#follow-a-submission)
to see where that decision happens.

Run `make layers` at the Linux root to check dependency direction. The
host library can be built without the terminal. The distribution's
`make unit-test` also exercises the separately built command and its
[dispatch model](../../../../cli/docs/02-dispatch.md).
