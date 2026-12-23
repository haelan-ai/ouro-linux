// SPDX-License-Identifier: MPL-2.0

//! `cli completion`: tab completion in the shell, put where the shell
//! looks for it, or taken out again. Each shell's hook runs this cli
//! with `COMPLETE` set, which prints the script that completes it, so the
//! script always fits the cli that answers it.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// A shell that tab completion can go in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Shell {
    Bash,
    Fish,
    Zsh,
}

/// Marks the line cli adds to a shell's startup file, so it can find
/// it again.
const MARK: &str = concat!("# ", env!("CLI"), "'s tab completion");

impl Shell {
    /// The shell `$SHELL` names, the one this computer's user logs in with.
    pub fn current() -> Result<Self, String> {
        let shell = env::var("SHELL").unwrap_or_default();
        match Path::new(&shell).file_name().and_then(|name| name.to_str()) {
            Some("bash") => Ok(Self::Bash),
            Some("fish") => Ok(Self::Fish),
            Some("zsh") => Ok(Self::Zsh),
            _ => Err(format!(
                "which shell? $SHELL is {shell:?}: name one, bash, fish or zsh"
            )),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Fish => "fish",
            Self::Zsh => "zsh",
        }
    }

    /// Where the hook goes: fish's completions folder, which fish reads
    /// when it first completes `cli`, or the shell's startup file.
    fn file(self, home: &Path) -> PathBuf {
        match self {
            Self::Fish => home.join(concat!(".config/fish/completions/", env!("CLI"), ".fish")),
            Self::Bash => home.join(".bashrc"),
            Self::Zsh => home.join(".zshrc"),
        }
    }

    /// The hook: runs `cli` to print the completion script, and loads
    /// it.
    fn hook(self, program: &Path) -> String {
        let program = program.display();
        match self {
            Self::Fish => format!("{MARK}\nCOMPLETE=fish {program} | source\n"),
            Self::Bash | Self::Zsh => {
                format!("source <(COMPLETE={} {program}) {MARK}\n", self.name())
            }
        }
    }
}

fn home() -> Result<PathBuf, String> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "$HOME isn't set".to_owned())
}

/// This cli, by its full path, for the hook to run.
fn program() -> Result<PathBuf, String> {
    env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|err| format!(concat!("finding this ", env!("CLI"), ": {err}"), err = err))
}

/// Puts the hook in `shell`'s place, in place of one cli put there
/// before.
pub fn install(shell: Shell) -> Result<(), String> {
    let file = shell.file(&home()?);
    let before = fs::read_to_string(&file).unwrap_or_default();
    let text = with_hook(shell, &before, &program()?);
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    }
    fs::write(&file, text).map_err(|err| format!("{}: {err}", file.display()))?;
    println!(
        "tab completion for {} is in {}; it starts in each new {} shell",
        shell.name(),
        file.display(),
        shell.name()
    );
    Ok(())
}

/// Takes the hook out of `shell`'s place.
pub fn remove(shell: Shell) -> Result<(), String> {
    let file = shell.file(&home()?);
    let Ok(before) = fs::read_to_string(&file) else {
        println!("tab completion for {} isn't installed", shell.name());
        return Ok(());
    };
    let after = without_hook(shell, &before);
    let result = match (shell, after.trim().is_empty()) {
        // The fish file is cli's own.
        (Shell::Fish, true) => fs::remove_file(&file),
        _ if after == before => {
            println!("tab completion for {} isn't installed", shell.name());
            return Ok(());
        }
        _ => fs::write(&file, after),
    };
    result.map_err(|err| format!("{}: {err}", file.display()))?;
    println!(
        "tab completion for {} is out of {}",
        shell.name(),
        file.display()
    );
    Ok(())
}

/// `text`, a shell's file, with cli's hook in it, once.
fn with_hook(shell: Shell, text: &str, program: &Path) -> String {
    let mut text = without_hook(shell, text);
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text + &shell.hook(program)
}

/// `text` without cli's hook.
fn without_hook(shell: Shell, text: &str) -> String {
    let mut lines: Vec<&str> = Vec::new();
    let mut skip = false;
    for line in text.lines() {
        if skip {
            skip = false;
            continue;
        }
        match shell {
            // The mark, then the hook on the next line.
            Shell::Fish if line == MARK => skip = true,
            Shell::Bash | Shell::Zsh if line.ends_with(MARK) => {}
            _ => lines.push(line),
        }
    }
    let mut text = lines.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hook_goes_in_once_and_comes_out_whole() {
        let program = Path::new(concat!("/os/target/release/", env!("CLI")));
        for shell in [Shell::Bash, Shell::Fish, Shell::Zsh] {
            let mine = "export EDITOR=vi\nalias ll='ls -l'\n";
            let once = with_hook(shell, mine, program);
            assert!(once.starts_with(mine), "{shell:?}");
            assert!(once.contains(&format!(
                concat!("COMPLETE={} /os/target/release/", env!("CLI")),
                shell.name()
            )));
            // Installing again, from another cli, replaces it.
            let again = with_hook(shell, &once, Path::new(concat!("/elsewhere/", env!("CLI"))));
            assert_eq!(again.matches("COMPLETE=").count(), 1, "{shell:?}");
            assert!(again.contains(concat!("/elsewhere/", env!("CLI"))));
            assert_eq!(without_hook(shell, &again), mine, "{shell:?}");
        }
        assert_eq!(
            without_hook(Shell::Fish, &with_hook(Shell::Fish, "", program)),
            ""
        );
    }
}
