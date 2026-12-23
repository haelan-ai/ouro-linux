# time

Keeps the clock.

## Why it is among the controllers

The platform wants time and does not care how it is produced. Other controllers could bring their own.

## Reading a clock poll

`time.Sync.v1.state` reports the poll that determined
`time/synchronized`. For servers taken directly from a Sync document,
`revision` identifies its record version and `observation` counts completed
checks from 1, including failures. Only `synced=1` confirms synchronization.
A configuration change starts a new poll. The old result stays under its
original revision until a new result arrives. A late reply from a superseded
poll cannot set the clock.

After a successful clock step the reported offset describes the clock
before the adjustment. The controller publishes `synced=0` and omits
`revision` and `observation` until a subsequent poll checks the adjusted
clock. A failed correction or an unanswered poll still counts as a failed
check.

The pair is also absent while waiting for DNS without an address to ask, for
lease or default servers, or when the applied servers cannot be matched to
the literal document.
