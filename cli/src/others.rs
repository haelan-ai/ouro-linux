// SPDX-License-Identifier: MPL-2.0

//! A person can install `ouro-garden` and type `ouro garden`. The shell
//! can ask the same program to complete its arguments. A built-in command
//! always owns its name, including in help and completion.
//!
//! Start at [`run_if_other`]. [`plan`] decides which program would receive
//! which words. Only the caller starts it. These programs run locally
//! with the user's environment. The depth limit prevents accidental
//! recursion among cooperating commands. It cannot constrain a program
//! that deliberately changes its environment.

use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::{self, Command},
};

/// What a command's program is called: `cli-` and its name.
const PREFIX: &str = concat!(env!("CLI"), "-");

/// How many commands deep this cli runs, as the one that ran it said.
const DEPTH: &str = concat!(env!("CLI_VARIABLE"), "_DEPTH");

/// The deepest cli looks for commands: one it runs may run cli
/// again once, and no further.
const DEEPEST: u32 = 2;

fn depth() -> u32 {
    env::var(DEPTH)
        .ok()
        .and_then(|depth| depth.parse().ok())
        .unwrap_or(0)
}

/// Whether `name` is a hash, as cargo names a test program: never a
/// command.
fn hashed(name: &str) -> bool {
    name.len() >= 8 && name.chars().all(|c| c.is_ascii_hexdigit())
}

/// Look beside the executable first, then in PATH order. Each name
/// appears once. Unit tests supply their own candidates to the planner.
fn installed() -> Vec<(String, PathBuf)> {
    if cfg!(test) || depth() >= DEEPEST {
        return Vec::new();
    }
    let me = env::current_exe()
        .ok()
        .and_then(|exe| exe.canonicalize().ok());
    // Its own folder, as git looks in its exec path, unless it's cargo's
    // folder of test programs.
    let own = me
        .as_ref()
        .and_then(|exe| exe.parent())
        .filter(|dir| dir.file_name().is_none_or(|name| name != "deps"))
        .map(Path::to_owned);
    let path = env::var_os("PATH").unwrap_or_default();
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for dir in own.into_iter().chain(env::split_paths(&path)) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut here: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter_map(|entry| {
                let file = entry.file_name().to_str()?.to_owned();
                let name = file.strip_prefix(PREFIX)?;
                let valid = !name.is_empty()
                    && !hashed(name)
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
                let itself = me.is_some() && entry.path().canonicalize().ok() == me;
                (valid && !itself && runs(&entry.path())).then(|| (name.to_owned(), entry.path()))
            })
            .collect();
        here.sort();
        for (name, program) in here {
            if !found.iter().any(|(known, _)| *known == name) {
                found.push((name, program));
            }
        }
    }
    found
}

/// Clap generates commands such as `help` when building the parser.
/// Inspect a finished parser before adding any external names to it.
struct BuiltIns(clap::Command);

impl BuiltIns {
    fn new(mut command: clap::Command) -> Self {
        command.build();
        Self(command)
    }

    fn permits_external(&self, name: &str) -> bool {
        !name.starts_with('-') && self.0.find_subcommand(name).is_none()
    }
}

/// The help and completion menus must reserve the same names as dispatch.
pub fn external(command: &clap::Command) -> Vec<(String, PathBuf)> {
    let built_in = BuiltIns::new(command.clone());
    let mut commands = installed();
    commands.retain(|(name, _)| built_in.permits_external(name));
    commands
}

/// Whether `path` is a file this user may run.
fn runs(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// What the command at `program` says it is: the first line of its
/// `--help`.
pub fn about(program: &Path) -> String {
    Command::new(program)
        .arg("--help")
        // As deep as cli lets: if it runs cli, that looks no further.
        .env(DEPTH, DEEPEST.to_string())
        .stdin(process::Stdio::null())
        .stderr(process::Stdio::null())
        .output()
        .ok()
        .and_then(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

/// Returning `None` leaves the original arguments with the local parser.
/// Delay the directory scan until we know this name can be delegated.
fn plan(
    built_in: &BuiltIns,
    args: &[OsString],
    completing: bool,
    index: Option<usize>,
    depth: u32,
    discover: impl FnOnce() -> Vec<(String, PathBuf)>,
) -> Option<Command> {
    if depth >= DEEPEST {
        return None;
    }
    let name_at = if completing {
        // COMPLETE=<shell> ouro -- ouro garden <word...>
        // The local parser completes the command name itself.
        if args.get(1)? != "--" || args.len() <= 4 {
            return None;
        }
        3
    } else {
        1
    };
    let name = args.get(name_at)?.to_str()?;
    if !built_in.permits_external(name) {
        return None;
    }
    let (_, program) = discover().into_iter().find(|(known, _)| known == name)?;
    let rest = &args[name_at + 1..];
    let mut command = Command::new(&program);
    if completing {
        // Two words become one executable path. The word the shell is
        // completing moves one position to the left.
        command.arg("--").arg(&program).args(rest);
        if let Some(index) = index {
            command.env("_CLAP_COMPLETE_INDEX", index.saturating_sub(1).to_string());
        }
    } else {
        command.args(rest);
    }
    command.env(DEPTH, (depth + 1).to_string());
    Some(command)
}

/// Give the child the path back to this executable. A delegated command
/// determines the exit status of the original invocation.
pub fn run_if_other(built_in: clap::Command) {
    let args: Vec<OsString> = env::args_os().collect();
    let completing = env::var_os("COMPLETE").is_some_and(|shell| !shell.is_empty() && shell != "0");
    let index = env::var("_CLAP_COMPLETE_INDEX")
        .ok()
        .and_then(|i| i.parse().ok());
    let Some(mut command) = plan(
        &BuiltIns::new(built_in),
        &args,
        completing,
        index,
        depth(),
        installed,
    ) else {
        return;
    };
    if let Ok(program) = env::current_exe() {
        command.env(env!("CLI_VARIABLE"), program);
    }
    match command.status() {
        Ok(status) => process::exit(status.code().unwrap_or(1)),
        Err(err) => {
            eprintln!(
                concat!(env!("CLI"), ": running {}: {err}"),
                Path::new(command.get_program()).display(),
                err = err
            );
            process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write;

    #[test]
    fn a_hash_or_a_test_run_finds_no_commands() {
        assert!(hashed("7de0c52f8aa1bcff"));
        assert!(!hashed("inventory"));
        assert!(!hashed("cafe"));
        // Its own tests never run another program.
        assert!(installed().is_empty());
    }

    fn commands() -> BuiltIns {
        BuiltIns::new(
            clap::Command::new("ouro").subcommand(clap::Command::new("read").alias("show")),
        )
    }

    #[test]
    fn generated_help_and_aliases_are_reserved_before_discovery() {
        use clap::CommandFactory;
        let real = BuiltIns::new(crate::Cli::command());
        assert!(!real.permits_external("help"));
        let built_in = commands();
        for name in ["read", "show", "help", "--help"] {
            let args = ["ouro".into(), name.into()];
            assert!(
                plan(&built_in, &args, false, None, 0, || panic!(
                    "scanned for {name}"
                ))
                .is_none()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_argument_can_contain_bytes_that_are_not_text() {
        use std::os::unix::ffi::OsStringExt;
        let raw = OsString::from_vec(vec![0xff, b' ', 0xfe]);
        let args = ["ouro".into(), "garden".into(), raw.clone()];
        let child = plan(&commands(), &args, false, None, 0, || {
            vec![("garden".into(), "ouro-garden".into())]
        })
        .unwrap();
        assert_eq!(child.get_args().collect::<Vec<_>>(), [raw.as_os_str()]);
    }

    #[test]
    fn missing_command_and_incomplete_completion_stay_local() {
        let built_in = commands();
        for args in [
            vec![],
            vec!["ouro".into()],
            vec!["ouro".into(), "--".into()],
        ] {
            assert!(plan(&built_in, &args, true, None, 0, || panic!("scanned")).is_none());
        }
        let args = [
            "ouro".into(),
            "--".into(),
            "ouro".into(),
            "garden".into(),
            "".into(),
        ];
        let child = plan(&built_in, &args, true, None, 0, || {
            vec![("garden".into(), "ouro-garden".into())]
        })
        .unwrap();
        assert!(child.get_args().eq(["--", "ouro-garden", ""]));
        assert!(
            child
                .get_envs()
                .all(|(name, _)| name != "_CLAP_COMPLETE_INDEX")
        );
    }

    /// Observe the actual program, arguments and environment overrides
    /// selected by the planner. No subprocesses run in this comparison.
    #[test]
    fn dispatch_cases() {
        use clap::CommandFactory;
        // Use the real vocabulary. If navigation stops being built in,
        // an installed program could intercept a query or its completion.
        let built_in = BuiltIns::new(crate::Cli::command());
        let mut table = String::from("case\tprogram\tdepth\tindex\targuments\n");
        let mut delegated = 0;
        for i in 0..1024_u32 {
            let bit = |n: u32| i & (1 << n) != 0;
            let name = ["garden", "navigate", "help", "--flag"][((i >> 7) & 3) as usize];
            let mut args = vec![OsString::from("ouro")];
            if bit(2) {
                args.push(if bit(6) { "missing" } else { "--" }.into());
                args.push("ouro".into());
            }
            args.push(name.into());
            if bit(3) && name == "navigate" {
                args.extend(["why", "network/resolvable", "--limit", "16"].map(OsString::from));
            } else if bit(3) {
                args.extend(["leaf", "two words", "--x"].map(OsString::from));
            }
            let candidates = || {
                vec![
                    (if bit(4) { name } else { "fern" }.into(), "beside".into()),
                    (if bit(5) { name } else { "rose" }.into(), "path".into()),
                ]
            };
            let index = if bit(9) { 0 } else { 3 };
            let Some(child) = plan(&built_in, &args, bit(2), Some(index), i & 3, candidates) else {
                writeln!(table, "{i}\t-\t-\t-\t-").unwrap();
                continue;
            };
            delegated += 1;
            let setting = |name: &str| {
                child
                    .get_envs()
                    .find(|(key, _)| *key == name)
                    .and_then(|(_, value)| value?.to_str())
                    .unwrap_or("-")
            };
            let program = child.get_program().to_str().unwrap();
            let words = child
                .get_args()
                .map(|word| word.to_str().unwrap())
                .collect::<Vec<_>>();
            let arguments = if words.is_empty() {
                "-".to_owned()
            } else {
                words.join("|")
            };
            writeln!(
                table,
                "{i}\t{program}\t{}\t{}\t{arguments}",
                setting(DEPTH),
                setting("_CLAP_COMPLETE_INDEX")
            )
            .unwrap();
        }
        assert_eq!(delegated, 60);
        if let Some(output) = env::var_os("DISPATCH_OUT") {
            std::fs::write(output, table).unwrap();
        }
    }
}
