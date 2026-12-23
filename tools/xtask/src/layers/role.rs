// SPDX-License-Identifier: MPL-2.0

//! A directory answers where to read. The role of the code there answers
//! which packages it may use. For example, `src/boot/init` and `src/state/api`
//! have different responsibilities but the same dependency boundary.
//!
//! The finite decision in [Role::decide] is compared with Architecture.lean.
//! Tests for [Role::of] cover the mapping from the actual tree to that model.

use std::path::{Component, Path};

pub(super) const PROTOCOL_FOLDER: &str = "src/contract";
pub(super) const PLATFORM_FOLDER: &str = "src/machine";
pub(super) const CONTROLLERS_FOLDER: &str = "src/systems";
const REASONING_FOLDER: &str = "src/inference";
const CLIENTS_FOLDER: &str = "src/host";

/// These packages use config, which depends on the platform gateway.
/// Re-exporting them from that gateway would make a cycle. A direct
/// dependency on one of them still has to follow the permitted direction.
pub(super) const PAST_THE_GATEWAY: [&str; 4] = [
    "src/node/cluster/members",
    "src/machine/storage/layout",
    "src/machine/terminal/view",
    "src/machine/terminal/wizard",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Role {
    Protocol,
    Platform,
    Controllers,
    Reasoning,
    Clients,
    Records,
    Tools,
}

/// How the target package is exposed. This belongs to the destination.
/// No manifest can declare an exception for a dependency it wants to add.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Access {
    Gateway,
    Inner,
    Exception,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Decision {
    Allowed,
    WrongDirection,
    NeedsGateway,
}

impl Role {
    /// Accept canonical package directories relative to this workspace.
    /// A new root or an ambiguous home in state needs an explicit decision.
    pub(super) fn of(path: &Path) -> Option<Self> {
        if path
            .components()
            .any(|p| !matches!(p, Component::Normal(_)))
        {
            return None;
        }
        if path == Path::new(PROTOCOL_FOLDER) {
            return Some(Self::Protocol);
        }
        for (home, role) in [
            (PLATFORM_FOLDER, Self::Platform),
            ("src/boot", Self::Platform),
            ("src/node", Self::Platform),
            (CONTROLLERS_FOLDER, Self::Controllers),
            (REASONING_FOLDER, Self::Reasoning),
            (CLIENTS_FOLDER, Self::Clients),
            ("tools", Self::Tools),
            ("examples", Self::Tools),
            ("tests", Self::Tools),
        ] {
            if path.starts_with(home) {
                return Some(role);
            }
        }
        // The state processes have platform privileges. Applications can
        // share the record libraries without importing those processes.
        match path
            .strip_prefix("src/state")
            .ok()?
            .iter()
            .next()?
            .to_str()?
        {
            "api" | "service" | "journal" => Some(Self::Platform),
            "config" | "store" | "controller" | "envelope" | "harness" | "yaml" => {
                Some(Self::Records)
            }
            _ => None,
        }
    }

    pub(super) fn gateway(self) -> Option<&'static str> {
        match self {
            Self::Protocol => Some(PROTOCOL_FOLDER),
            Self::Platform => Some(PLATFORM_FOLDER),
            Self::Controllers => Some(CONTROLLERS_FOLDER),
            Self::Reasoning => Some(REASONING_FOLDER),
            Self::Clients => Some(CLIENTS_FOLDER),
            Self::Records | Self::Tools => None,
        }
    }

    pub(super) fn access(self, path: &Path) -> Access {
        if self.gateway().is_some_and(|root| path == Path::new(root)) {
            Access::Gateway
        } else if PAST_THE_GATEWAY.iter().any(|p| path == Path::new(p)) {
            Access::Exception
        } else {
            Access::Inner
        }
    }

    /// First check direction. Even a public gateway cannot make a dependency
    /// on a client safe for a node. Then check whether the consumer can
    /// name this particular package inside the destination.
    pub(super) fn decide(self, to: Self, access: Access) -> Decision {
        use Role::*;

        let direction = match self {
            // The contract imports only the portable library outside Linux.
            Protocol => false,
            Platform | Records => matches!(to, Protocol | Platform | Records),
            Controllers => matches!(to, Protocol | Platform | Records | Controllers),
            Reasoning => !matches!(to, Clients | Tools),
            Clients => to != Tools,
            Tools => true,
        };
        if !direction {
            return Decision::WrongDirection;
        }
        if self == to
            || matches!(self, Records | Tools)
            || to.gateway().is_none()
            || access != Access::Inner
        {
            Decision::Allowed
        } else {
            Decision::NeedsGateway
        }
    }
}
