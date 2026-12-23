// SPDX-License-Identifier: MPL-2.0

//! `cli logs`: what the node's programs wrote, and the kernel's
//! messages as the program `dmesg`. With no program named, every
//! program's lines come merged in time order, as the node sends them.
//! Each line starts with its time since the node booted, as dmesg's do;
//! a line written to stderr is marked `!` on a terminal.

use std::{
    ffi::OsStr,
    io::{self, IsTerminal, Write},
    time::Duration,
};

use clap_complete::CompletionCandidate;
use platform::journal::{Entry, Stream};

use crate::{endpoint::Endpoint, systems};

/// How long reaching the node, and each call when not following, waits.
const WAIT: Duration = Duration::from_secs(10);
/// How long completing a name waits for the node.
const COMPLETING: Duration = Duration::from_secs(2);
/// The kernel's messages, which init journals as a program of their own.
const KERNEL: &str = "dmesg";

/// Prints the last `lines` of `program`'s log, or every program's (0 for
/// all the node keeps), then, if `follow`, each new one until interrupted.
pub fn logs(
    endpoint: &Endpoint,
    program: Option<&str>,
    lines: u32,
    follow: bool,
) -> Result<(), String> {
    let marked = io::stdout().is_terminal();
    let mut out = io::stdout().lock();
    let mut print = |entry: &Entry| {
        // A closed pipe, as `| head` leaves, ends the command quietly.
        if writeln!(out, "{}", line(entry, program.is_none(), marked)).is_err() {
            std::process::exit(0);
        }
    };
    if follow {
        // Reached as any command reaches it; then, as a quiet program may
        // write nothing for hours, no wait for a line is too long.
        let mut node = endpoint
            .connect(Some(WAIT))
            .map_err(|err| err.to_string())?;
        node.set_timeout(None);
        let mut entries = node
            .follow_logs(program, lines)
            .map_err(|err| err.to_string())?;
        while let Some(entry) = entries.next_entry().map_err(|err| err.to_string())? {
            print(&entry);
        }
        return Ok(());
    }
    let mut node = endpoint
        .connect(Some(WAIT))
        .map_err(|err| err.to_string())?;
    let entries = node.logs(program, lines).map_err(|err| err.to_string())?;
    if let (Some(program), true) = (program, entries.is_empty()) {
        return Err(format!(
            concat!(
                "the node has kept no lines from {program}; ",
                env!("CLI"),
                " logs with no program shows them all"
            ),
            program = program
        ));
    }
    entries.iter().for_each(print);
    Ok(())
}

/// One entry as a line: its time since boot, its program unless only one
/// is shown, and its text, after `!` if it went to stderr and `marked`.
fn line(entry: &Entry, program: bool, marked: bool) -> String {
    let time = entry.time;
    let mut line = format!("{:>5}.{:06}", time.as_secs(), time.subsec_micros());
    if program {
        line.push_str(&format!("  {:<12}", entry.program));
    }
    line.push_str(if marked && entry.stream == Stream::Err {
        "  ! "
    } else {
        "  "
    });
    line.push_str(&entry.text);
    line.trim_end().to_owned()
}

/// The programs `current` could name: those the node runs, and the kernel.
pub fn complete(current: &OsStr) -> Vec<CompletionCandidate> {
    let current = current.to_string_lossy();
    let mut names = vec![KERNEL.to_owned()];
    if let Ok(mut node) = crate::Node::completing().connect(Some(COMPLETING)) {
        let programs = store::Collection::of(systems::PROGRAMS);
        names.extend(
            node.list(&programs)
                .unwrap_or_default()
                .into_iter()
                .map(|record| record.key.id),
        );
    }
    names.sort();
    names.dedup();
    names
        .into_iter()
        .filter(|name| name.starts_with(current.as_ref()))
        .map(CompletionCandidate::new)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(program: &str, micros: u64, stream: Stream, text: &str) -> Entry {
        Entry {
            program: program.to_owned(),
            time: Duration::from_micros(micros),
            stream,
            facility: None,
            text: text.to_owned(),
        }
    }

    #[test]
    fn a_line_is_its_time_since_boot_program_and_text() {
        let out = entry("apid", 12_345_678, Stream::Out, "listening");
        assert_eq!(
            line(&out, true, true),
            "   12.345678  apid          listening"
        );
        assert_eq!(line(&out, false, true), "   12.345678  listening");
    }

    #[test]
    fn stderr_is_marked_only_on_a_terminal() {
        let err = entry("dmesg", 1_000_001, Stream::Err, "oops\n");
        assert_eq!(line(&err, false, true), "    1.000001  ! oops");
        assert_eq!(line(&err, false, false), "    1.000001  oops");
    }
}
