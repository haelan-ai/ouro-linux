// SPDX-License-Identifier: MPL-2.0

//! The controllers: what the node does. This file is the layer's gateway:
//! read it top to bottom, then follow a path.
//!
//! The law: controllers keep the protocol as their platform hands it over,
//! and carry to any platform whose wants they produce. Here the wants are
//! networking, storage and time.
//!
//! They take from the platform: a store for records, and a start as their
//! own user with only what their declaration grants.
//! They give the layers above: records of what the node has and does,
//! conditions that say whether it holds, and intents to apply.
//!
//! They depend on their platform, and through it on the protocol, never the
//! other way, and on nothing in `src/inference` or `src/host`: `make layers`
//! fails otherwise.
//!
//! The parts, in the order init starts them. Each is its own program, and
//! the path is its entry file. Within a step init starts them by name; the
//! parts then wait on each other through records and conditions.
//!
//! Before the disk keys are locked:
//! - `storage/devices/src/main.rs`: each disk and partition, as records.
//! - `storage/volumes/src/main.rs`: keeps `state` and `pki` encrypted and
//!   open, and mounts the extensions.
//!
//! After:
//! - `kernel/src/main.rs`: what the kernel holds: processes, modules, why
//!   the boot before died.
//! - `network/src/main.rs`: links, addresses, routes, the hostname, the
//!   resolver and DHCP; answers reset, offer and the checks.
//! - `node/src/main.rs`: the node as a whole: its programs, reboot and
//!   shutdown, and `node/ready`.
//! - `time/src/main.rs`: the clock in step with time servers.
//!
//! A controller owns its supporting libraries. For example, find the
//! DHCP client under network/. The features below expose the operations
//! that other roles may use.

// The doors the layers above use: for each inner crate they reach, the
// items they name, and nothing else.

/// HTTP/1.0 GETs over TLS or plain TCP, following redirects: a file read as it comes, or what each step of a fetch found.
#[cfg(feature = "fetch")]
pub mod fetch {
    pub use ::fetch::{Body, direct, fetch, open};
}

/// Live checks: intents a plugin answers once, now, changing nothing, each described by its own schema and answered in its own state record.
#[cfg(feature = "checks")]
pub mod checks {
    pub use ::checks::{About, LIFETIME};
}

/// dm-verity hash trees, as `veritysetup format` writes them for an extension: the tree and its root hash.
#[cfg(feature = "verity")]
pub mod verity {
    pub use ::verity::{BLOCK, Tree, tree, tree_of};
}

/// Base-image plugin: publishes each network link as network.Link.v1.state, and brings links up or down to match network.Link.v1.configuration.
#[cfg(feature = "network")]
pub mod network {
    pub use ::network::settings::KINDS;
    pub use ::network::{live, observations, owner, reset_schema};
}

/// Base-image plugin: keeps the system clock in step with time servers over SNTP.
#[cfg(feature = "time")]
pub mod time {
    pub use ::time::{QUERY, owner};
}
