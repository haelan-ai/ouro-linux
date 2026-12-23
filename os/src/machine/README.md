# The machine

A disk has a size even before a program publishes it. The kernel can
report that size. A controller decides when to publish an observation.
The distinction tells you where to start reading.

1. Open [the machine gateway](gateway.rs). Follow the `disk` feature into
   [the disk library](storage/disk/). This is how a program gets the code
   for the operation.
2. Open [the device controller](../systems/storage/devices/). Its
   declaration describes the program that needs access. Its code turns
   what the kernel reports into records.
3. A program waiting for storage can use the condition and the volume
   fields defined in the gateway. It needs no import of the controller.
   [The build checks](../../docs/04-dependencies.md) enforce that direction.

The [routing calculation](linux/routing.rs) can predict which next hop an
IPv4 destination would use if one additional route were installed. Give
it the selected path for that destination and the proposed prefix, link
and optional gateway. It assumes longest-prefix selection in an otherwise
unchanged main table. Equal prefixes leave the choice unresolved.
A route without a gateway uses the destination itself on the named link.
Neither installation nor reachability follows from this comparison.

[Boards](boards/) describe hardware. The [kernel](kernel/) supplies its
drivers. [Linux interfaces](linux/) expose operations to Rust.
[Security](security/) covers evidence, signatures, declarations and
firmware. [Storage](storage/) holds disk access and layout.
[Terminal](terminal/) handles the screen and interaction.
