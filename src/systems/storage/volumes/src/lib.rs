// SPDX-License-Identifier: MPL-2.0

//! The volume plugin's extensions, as far as they don't touch the kernel:
//! the pins, which half holds an extension, and its dm-verity table. None
//! of it needs Linux, so it builds and is tested on any host; the plugin
//! itself, in `main.rs`, opens and mounts them.

pub mod extension;
