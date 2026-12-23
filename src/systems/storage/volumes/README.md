# volumes

Opens the encrypted volumes and mounts them.

## Why it is among the controllers

The platform wants storage and does not care how it is produced. This half makes it usable.

## Where the line is a judgment

It uses the platform's `tpm` library directly and unseals through `trust`. Of the controllers it is the only one that keeps init's mount namespace and runs without Landlock.
