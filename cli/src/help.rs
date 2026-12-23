// SPDX-License-Identifier: MPL-2.0

//! Describe the commands available in this terminal. Built-in names take
//! precedence over discovered programs in both this list and dispatch.

use crate::{Cli, others};
use clap::CommandFactory;

/// The commands as `--help` lists them, a group to a paragraph under its
/// heading: the organization's side first, then reading and changing the
/// node's records, then watching and upgrading it, then its models, then
/// cli's own.
pub(super) const GROUPS: &[(&str, &[&str])] = &[
    ("Project", &["project"]),
    (
        "Organization",
        &[
            "organization",
            "release",
            "extension",
            "media",
            "unlock",
            "lock",
        ],
    ),
    (
        "Records",
        &[
            "get", "navigate", "search", "focus", "fetch", "apply", "delete", "config", "drill",
        ],
    ),
    (
        "Node",
        &[
            "node", "use", "console", "shell", "logs", "verify", "stage", "upgrade", "cluster",
        ],
    ),
    ("Inference", &["model", "inference"]),
    (concat!(env!("CLI")), &["intents", "completion", "help"]),
];

/// The command line, with its commands listed in [`GROUPS`].
/// `command`, every help line saying the CLI's built name where its source
/// says `cli`: its name (`cli lock`), its home (`~/.cli`) and its
/// variables (`CLI_HOME`), as the build gives them.
fn branded(command: clap::Command) -> clap::Command {
    let mut command = command;
    if let Some(about) = command.get_about().map(ToString::to_string) {
        command = command.about(rename(&about));
    }
    if let Some(about) = command.get_long_about().map(ToString::to_string) {
        command = command.long_about(rename(&about));
    }
    command
        .mut_args(|arg| {
            let mut arg = arg;
            if let Some(help) = arg.get_help().map(ToString::to_string) {
                arg = arg.help(rename(&help));
            }
            if let Some(help) = arg.get_long_help().map(ToString::to_string) {
                arg = arg.long_help(rename(&help));
            }
            arg
        })
        .mut_subcommands(branded)
}

/// `text` with the word `cli`, and `CLI_` before a variable's name, as the
/// build names them; `src/host/client`, a path, stays.
pub(super) fn rename(text: &str) -> String {
    let text = text.replace("CLI_", &format!("{}_", host::VARIABLES));
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find("cli") {
        let before = rest[..at].chars().next_back();
        let after = rest[at + 3..].chars().next();
        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        out.push_str(&rest[..at]);
        // A path's folder (`src/host/client`) stays; a home (`~/.cli/`) doesn't.
        out.push_str(match word(before) || before == Some('/') || word(after) {
            true => "cli",
            false => host::NAME,
        });
        rest = &rest[at + 3..];
    }
    out.push_str(rest);
    out
}

pub(super) fn command() -> clap::Command {
    let mut command = branded(Cli::command());
    // Commands installed beside it, each a subcommand that takes anything,
    // so its name completes and help lists it; cli runs it before it
    // parses (`others`). What each is, only when help is shown, since
    // asking takes running each.
    // Only when asked by name: `all` of no arguments is true.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let helping = !args.is_empty()
        && args
            .iter()
            .all(|arg| matches!(arg.as_str(), "-h" | "--help" | "help"));
    let mut others = Vec::new();
    for (name, program) in others::external(&command) {
        let about = if helping {
            others::about(&program)
        } else {
            String::new()
        };
        command = command.subcommand(
            // clap names a command by a lasting string: cli runs once.
            clap::Command::new(&*Box::leak(name.clone().into_boxed_str()))
                .about(about.clone())
                .disable_help_flag(true)
                .arg(
                    clap::Arg::new("args")
                        .num_args(0..)
                        .trailing_var_arg(true)
                        .allow_hyphen_values(true),
                ),
        );
        others.push((name, about));
    }
    command.build();
    let width = GROUPS
        .iter()
        .flat_map(|(_, group)| group.iter())
        .map(|name| name.len())
        .max()
        .unwrap_or(0);
    // Each heading styled as clap styles its own, such as Options.
    let header = *command.get_styles().get_header();
    let groups: Vec<String> = GROUPS
        .iter()
        .map(|(heading, group)| {
            let lines: String = group
                .iter()
                .map(|name| {
                    let about = command
                        .find_subcommand(name)
                        .and_then(|sub| sub.get_about())
                        .map(ToString::to_string)
                        .unwrap_or_default();
                    format!("  {name:width$}  {about}\n")
                })
                .collect();
            format!("{header}{heading}:{header:#}\n{lines}")
        })
        .chain((!others.is_empty()).then(|| {
            let lines: String = others
                .iter()
                .map(|(name, about)| format!("  {name:width$}  {about}\n"))
                .collect();
            format!("{header}Other commands:{header:#}\n{lines}")
        }))
        .collect();
    command
        .after_help(
            "Each record has an address TYPE[/ID]. The type includes its namespace. The three classes are\n  \
             intent   what you apply: kept until you replace it, or for its lifetime   (apply, get)\n  \
             state    what the node writes                                             (get, console)\n  \
             secret   what the node hands out once                                     (fetch)",
        )
        .help_template(format!(
        "{{about-with-newline}}\n{{usage-heading}} {{usage}}\n\n{}\n{header}Options:{header:#}\n{{options}}{{after-help}}",
        groups.join("\n")
    ))
}
