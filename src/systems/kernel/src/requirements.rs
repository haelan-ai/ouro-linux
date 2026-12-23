// SPDX-License-Identifier: MPL-2.0

//! What the image asks of the kernel it runs on, held against the kernel
//! that runs: the build's own list (`platform::plugin::kernel::PATH`, KSPP's, init's,
//! each part's and the board's), one record per config option and per
//! command-line option, and the condition `kernel/hardened`.
//!
//! ```text
//! kernel.Option.v1.state/CONFIG_MODULES
//! wanted: y
//! sources: init,kernel
//! away: n from kspp
//! actual: unverified at runtime
//! holds: unverified
//! source: kernel
//! ```
//!
//! The command line is read from `/proc/cmdline`. A config option is
//! readable only through `/proc/config.gz`, which needs IKCONFIG and a
//! gzip inflater the node doesn't have, so config options say
//! `holds=unverified`: the build checked them, against the config it
//! resolved, and the image that carries it is measured. `away=` lines are
//! what `src/machine/kernel/config` names under "Away from what's asked", departures
//! with a reason, which the condition doesn't count.

pub const OPTION_STATE: &str = "kernel.Option.v1.state";
pub const PARAMETER_STATE: &str = "kernel.Parameter.v1.state";
/// The condition that holds while every requirement that can be checked
/// on the running kernel, but those named as departures, holds
/// (`platform::plugin::kernel::hold`).
pub const HARDENED: &str = "hardened";

/// `kernel.Option.v1.state`'s fields.
pub const OPTION: &[config::schema::Observed] = &[
    fact(
        "wanted",
        "the value asked: y, m, n for not set, a number or text",
    ),
    fact(
        "sources",
        "who asked it, commas between: kspp, init, a part or a board",
    ),
    fact(
        "away",
        "a value asked that kernel/config names as a departure, with who asked it, a line each",
    ),
    fact("actual", "the value the running kernel has"),
    fact("holds", "true, false, or unverified"),
];

/// `kernel.Parameter.v1.state`'s fields.
pub const PARAMETER: &[config::schema::Observed] = &[
    fact(
        "wanted",
        "the options asked of the command line, and the config option that does the same, if one does",
    ),
    fact(
        "sources",
        "who asked it, commas between: kspp, init, a part or a board",
    ),
    fact("away", "yes when kernel/config names it as a departure"),
    fact(
        "actual",
        "each option as the running kernel's command line has it, or absent",
    ),
    fact("holds", "true, false, or unverified"),
];

const fn fact(name: &'static str, description: &'static str) -> config::schema::Observed {
    config::schema::Observed {
        name,
        shape: config::schema::Shape::Text,
        nature: config::schema::Nature::Fact,
        description,
    }
}
