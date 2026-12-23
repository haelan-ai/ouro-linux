# Controllers

Take [the clock](time/src/main.rs). A person can ask the node to use a
time source before the node can reach that source. The controller has to
keep trying as records change. That is why the setting and the observation
can exist independently.

Follow [networking](network/src/main.rs) for the conditions the clock
needs. Follow [devices](storage/devices/) and [volumes](storage/volumes/)
for another example. One program reports what disks exist. The other
uses that information to open and mount storage.

[Kernel observations](kernel/) and [node readiness](node/) describe the
machine from different perspectives. [Checks](checks/) supplies shared
terms for asking questions. The [gateway](gateway.rs) shows which pieces
other packages can import. The declarations say which records programs
exchange. Run `make wants` at the repository root to check the latter.
