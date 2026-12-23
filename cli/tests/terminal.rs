// SPDX-License-Identifier: MPL-2.0

//! Exercise the same executable a person runs, including command discovery,
//! which the parser's unit tests deliberately turn off. A clean checkout
//! checks these behaviors by itself. With OLD_CLI set, it also compares the
//! previous executable's exact output and exit status for every invocation.

use std::{
    collections::BTreeMap,
    env, fs,
    path::PathBuf,
    process::{self, Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const NAME: &str = env!("CLI");
const PREFIX: &str = env!("CLI_VARIABLE");

struct Terminal(PathBuf);

impl Terminal {
    fn program(&self) -> PathBuf {
        self.0.join(NAME)
    }

    fn command(&self, args: &[&str]) -> Command {
        // Only the fixtures in this directory are discoverable. No real
        // home, credentials, node selection or other shell settings enter.
        let mut command = Command::new(self.program());
        command
            .current_dir(&self.0)
            .env_clear()
            .env("HOME", &self.0)
            .env(format!("{PREFIX}_HOME"), self.0.join("data"))
            .env("PATH", &self.0)
            .stdin(Stdio::null())
            .args(args);
        command
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

type Transcript = BTreeMap<String, Output>;

fn compare(exercise: impl Fn(&Terminal) -> Transcript) {
    // Reuse the same *path* for both visits because help, diagnostics and
    // generated shell completions can print an absolute path. Each visit
    // starts with an empty directory and its own copy of the executable.
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = env::temp_dir().canonicalize().unwrap().join(format!(
        "{NAME}-terminal-{}-{nonce}-{number}",
        process::id()
    ));
    let visit = |source: PathBuf| {
        fs::create_dir(&dir).unwrap();
        let terminal = Terminal(dir.clone());
        fs::copy(source, terminal.program()).unwrap();
        exercise(&terminal)
    };
    let previous = env::var_os("OLD_CLI").map(|file| visit(file.into()));
    let current = visit(env!(concat!("CARGO_BIN_EXE_", env!("CLI"))).into());
    if let Some(previous) = previous {
        assert!(previous.keys().eq(current.keys()), "command paths changed");
        for (path, expected) in previous {
            assert_eq!(current[&path], expected, "different behavior for {path}");
        }
    }
}

#[test]
fn every_command_explains_itself() {
    compare(|terminal| {
        // The holder is private to unlock and deliberately absent from
        // public help. Discover all public paths from the command groups.
        let mut pending = vec![String::new(), "organization hold".to_owned()];
        let mut pages = Transcript::new();
        while let Some(path) = pending.pop() {
            let mut args: Vec<_> = path.split_whitespace().collect();
            args.push("--help");
            let output = terminal.command(&args).output().unwrap();
            assert!(output.status.success(), "{args:?} failed with {output:?}");
            assert!(output.stderr.is_empty(), "{args:?} wrote to stderr");
            let mut lines = std::str::from_utf8(&output.stdout).unwrap().lines();
            let usage = lines.find(|line| line.starts_with("Usage: ")).unwrap();
            if usage.contains("<COMMAND>") {
                for line in lines.take_while(|line| *line != "Options:") {
                    let Some(row) = line.strip_prefix("  ") else {
                        continue;
                    };
                    let name = row.split_whitespace().next().unwrap();
                    // Every group offers the same generated help command.
                    if name != "help" {
                        pending.push(format!("{path} {name}").trim_start().to_owned());
                    }
                }
            }
            assert!(pages.insert(path, output).is_none(), "duplicate help path");
        }
        // Include the root and every existing path, including the holder.
        assert!(pages.len() >= 65, "only {} help pages", pages.len());
        pages
    });
}

#[test]
fn errors_and_shell_completions_keep_their_streams_and_status() {
    compare(|terminal| {
        let mut transcript = Transcript::new();
        for args in [
            &["no-such-command"][..],
            &["get", "--output", "no-such-format"],
            &["organization", "hold", "--no-such-option"],
            &["completion", "install", "no-such-shell"],
        ] {
            let output = terminal.command(args).output().unwrap();
            assert_eq!(output.status.code(), Some(2), "{args:?} gave {output:?}");
            assert!(output.stdout.is_empty());
            assert!(!output.stderr.is_empty());
            transcript.insert(args.join(" "), output);
        }
        for shell in ["bash", "fish", "zsh"] {
            let output = terminal
                .command(&[])
                .env("COMPLETE", shell)
                .output()
                .unwrap();
            assert!(output.status.success(), "{shell} gave {output:?}");
            assert!(!output.stdout.is_empty());
            assert!(output.stderr.is_empty());
            transcript.insert(format!("COMPLETE={shell}"), output);
        }
        transcript
    });
}

#[test]
fn installing_the_examples_preserves_a_persons_own_intent() {
    compare(|terminal| {
        let dir = terminal.0.join("data/intents");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("reboot.yaml"), b"my own intent").unwrap();
        let installed = terminal.command(&["intents", "install"]).output().unwrap();
        assert!(installed.status.success(), "{installed:?}");
        assert_eq!(fs::read(dir.join("reboot.yaml")).unwrap(), b"my own intent");
        let created = fs::read_to_string(dir.join("shutdown.yaml")).unwrap();
        assert!(created.contains("kind: Shutdown"));
        assert!(created.contains("facet: action"));
        // Compare the contents as well as the paths printed on stdout.
        Transcript::from([(created, installed)])
    });
}

#[test]
fn external_commands_receive_the_original_words_and_return_their_own_status() {
    // This test executable doubles as the external command. The child
    // test runner receives only the words following the command name.
    let test = "external_commands_receive_the_original_words_and_return_their_own_status";
    let words = [
        "--exact",
        test,
        "--nocapture",
        "--test-threads=1",
        "one argument with spaces",
    ];
    if let Some(expected) = env::var_os("OURO_TEST_EXPECTED_CALLER") {
        assert_eq!(env::args().skip(1).collect::<Vec<_>>(), words);
        assert_eq!(env::var_os(PREFIX).unwrap(), expected);
        assert_eq!(env::var(format!("{PREFIX}_DEPTH")).unwrap(), "1");
        println!("fixture output");
        eprintln!("fixture diagnostic");
        process::exit(37);
    }

    compare(|terminal| {
        let help = || terminal.command(&["get", "--help"]).output().unwrap();
        let before = help();
        for name in ["get", "garden"] {
            let path = terminal.0.join(format!("{NAME}-{name}"));
            fs::copy(env::current_exe().unwrap(), path).unwrap();
        }
        // A program named like a built-in cannot replace it.
        assert_eq!(before, help());
        let output = terminal
            .command(&["garden"])
            .args(words)
            .env("OURO_TEST_EXPECTED_CALLER", terminal.program())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(37), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("fixture output"));
        assert!(String::from_utf8_lossy(&output.stderr).contains("fixture diagnostic"));
        Transcript::from([("get --help".into(), before), ("garden".into(), output)])
    });
}
