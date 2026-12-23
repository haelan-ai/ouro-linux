# node

The machine as one thing: the programs init runs, reboot and shutdown, the practice mark (`node.Practice.v1.configuration`, whether drills may run here), and the rollup of every condition into ready.

## Why it is among the controllers

What "ready" means depends on what these controllers are for. Other controllers would roll up other conditions.

## When can the node say it is ready?

A successful network report may arrive before a clock failure. [The watch](../../state/service/README.md#follow-a-watch) says how many opening reports to expect. [The node](src/conditions.rs) waits for all of them before evaluating the set. Its own `node/ready` counts toward delivery and contributes no evidence to the judgment. An interrupted watch withdraws the previous evidence.

A complete opening means every promised report arrived. It cannot establish that every sensor we wanted was present.

## Where the line is a judgment

The platform reads one record it writes: `boot` keeps an upgrade on `node/running`.
