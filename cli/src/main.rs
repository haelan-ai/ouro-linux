// SPDX-License-Identifier: MPL-2.0

//! Start here. The terminal selects an installed command or parses a
//! built-in one. Follow a built-in through arguments::Command and then
//! commands::run. The host library carries the evidence for the operation.
//! A failure at this boundary is reported once and never retried here.

mod arguments;
mod cluster;
mod commands;
mod completion;
mod console;
mod diff;
mod envelopes;
mod focus;
mod get;
mod help;
mod intents;
mod locking;
mod logs;
mod media;
mod model;
mod navigate;
mod others;
mod player;
mod rotation;
mod shell;
mod terminal;

#[cfg(test)]
mod tests;

use arguments::{Cli, Node};
use clap::{CommandFactory, FromArgMatches};
use clap_complete::CompleteEnv;
use commands::{
    configuration::{apply, sign},
    identity::{made, revocation},
};
use help::command;
use host::{endpoint, home, trust};
use std::process;
use view::{class, systems};

fn main() {
    // A command not built in, `cli-<name>`, runs, and completes, as
    // itself.
    others::run_if_other(Cli::command());
    // `COMPLETE=<shell> cli` prints the shell's completion script, and
    // the script runs cli again to complete each word.
    CompleteEnv::with_factory(command).complete();
    let cli = command()
        .try_get_matches()
        .and_then(|matches| Cli::from_arg_matches(&matches))
        .unwrap_or_else(|err| err.exit());
    if let Err(err) = commands::run(cli.command) {
        match get::refusal(&err) {
            Some(refused) => eprintln!("{refused}"),
            None => eprintln!(concat!(env!("CLI"), ": {err}"), err = err),
        }
        process::exit(1);
    }
}
