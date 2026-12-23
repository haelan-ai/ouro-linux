// SPDX-License-Identifier: MPL-2.0

//! Operations shared by programs that manage a node from another computer.
//!
//! Start with [nodes] to resolve a person's selection. Follow [trust] to see
//! what establishes the installation's identity. For a change, [history]
//! and [proposal] hold the review and [requests] follows an accepted
//! request to its answer. [stamp] and [upgrade] cover the programs the
//! organization agrees to run.
//! The caller supplies credentials. The node checks each operation.

/// Board descriptions used when preparing a release or installing a node.
pub use layout::board;
pub mod address;
pub mod ceremony;
pub mod drill;
pub mod endpoint;
pub mod envelope;
pub mod extension;
pub mod fleet;
pub mod history;
pub mod home;
pub mod install;
pub mod json;
pub mod layers;
pub mod links;
pub mod nodes;
pub mod organization;
pub mod piv;
pub mod project;
pub mod proposal;
pub mod requests;
pub mod rotate;
pub mod seal;
pub mod secrets;
pub mod secureboot;
pub mod sign;
pub mod signer;
pub mod stamp;
pub mod trust;
pub mod upgrade;

/// All clients use the same program name to find an organization's files.
pub const NAME: &str = env!("CLI");

/// The prefix of its variables: `NAME` in capitals.
pub const VARIABLES: &str = env!("CLI_VARIABLE");

/// Its variable `suffix`, such as `HOME`: `<VARIABLES>_<suffix>`.
pub fn variable(suffix: &str) -> String {
    format!("{VARIABLES}_{suffix}")
}
