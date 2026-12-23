// SPDX-License-Identifier: MPL-2.0

//! Run the terminal with the identity and home directory of a participant in
//! an experiment.

use crate::{Result, ceremony, work};
use lab::LABEL;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Parallel scenarios share a release directory. Accept another writer's
/// link only when it names the very same target.
fn link(target: &Path, path: &Path) -> std::io::Result<()> {
    match std::os::unix::fs::symlink(target, path) {
        Err(err)
            if err.kind() == std::io::ErrorKind::AlreadyExists
                && fs::read_link(path).is_ok_and(|existing| existing == target) =>
        {
            Ok(())
        }
        result => result,
    }
}

/// The run's organization in `home`, as a person's cli keeps one:
/// `organizations/run`, its ceremony's `public` and `private` (the run's
/// own, linked), and in `releases` each stamped release the run built, so
/// cli knows the nodes' images by them; and the project whose release key signs
/// the images the CLI packs.
pub(super) fn run_organization(home: &Path) -> Result {
    fs::create_dir_all(home)?;
    link(&ceremony::development_project().dir, &home.join("project"))?;
    let organization = home.join("organizations/run");
    let releases = organization.join("releases");
    fs::create_dir_all(&releases)?;
    for part in ["public", "private"] {
        link(&ceremony::dir().join(part), &organization.join(part))?;
    }
    for entry in fs::read_dir(work().join("releases"))?.flatten() {
        let stamped = entry.path().join("stamped.tar");
        if stamped.exists() {
            link(
                &stamped,
                &releases.join(entry.file_name()).with_extension("tar"),
            )?;
        }
    }
    Ok(())
}

/// The cli binary, run as a person would, with its own home, and the
/// node's address and the admin's credentials once there is a node.
#[derive(Clone)]
pub(super) struct Tool {
    pub(super) program: PathBuf,
    pub(super) home: PathBuf,
    pub(super) endpoint: Option<(String, String)>,
    /// Whose organization it works for: the run's, kept in its own home as
    /// a person's is, or the environment make gave (`CLI_HOME`,
    /// `CLI_ORGANIZATION`), for the smoke test.
    pub(super) organization: Organization,
}

#[derive(Clone, Copy)]
pub(super) enum Organization {
    Run,
    Given,
}

impl Tool {
    /// Runs cli with `args`, and returns whether it succeeded and what
    /// it printed, both streams.
    pub(super) fn run(&self, args: &[&str]) -> std::result::Result<(bool, String), String> {
        let output = self
            .command(args)?
            .output()
            .map_err(|err| format!(concat!("running ", env!("CLI"), ": {err}"), err = err))?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let label = LABEL.get();
        for line in text.lines() {
            println!(
                concat!("[{label}] ", env!("CLI"), " {}: {line}"),
                args.join(" "),
                label = label,
                line = line
            );
        }
        Ok((output.status.success(), text))
    }

    /// cli with `args`, as `run` runs it, to start some other way.
    pub(super) fn command(&self, args: &[&str]) -> std::result::Result<Command, String> {
        let mut command = Command::new(&self.program);
        command
            .args(args)
            .env("HOME", &self.home)
            // Run in the scenario's own folder, so a path cli writes by
            // default (target/NAME.pki, target/NAME.signer.pki) lands there,
            // never in the developer's target/.
            .current_dir(self.home.parent().unwrap_or(&self.home))
            .env_remove(host::variable("SIGNER"))
            .env_remove(host::variable("CREDENTIALS"))
            .stdin(Stdio::null());
        if let Organization::Run = self.organization {
            // Nothing of make's environment: a home of its own, where the
            // run's organization is the only one.
            let home = self.home.join(concat!(".", env!("CLI")));
            run_organization(&home).map_err(|err| format!("the run's organization: {err}"))?;
            command
                .env(host::variable("HOME"), home)
                .env_remove(host::variable("ORGANIZATION"));
        }
        if let Some((endpoint, credentials)) = &self.endpoint
            && !matches!(
                args.first(),
                Some(&"organization") | Some(&"release") | Some(&"node") | Some(&"intents")
            )
        {
            command
                .args(["--node", endpoint])
                .args(["--credentials", credentials]);
        }
        Ok(command)
    }

    /// Runs cli with `args`, and fails unless it succeeded as
    /// `succeeds` says and printed `says`.
    pub(super) fn expect(
        &self,
        args: &[&str],
        succeeds: bool,
        says: &str,
    ) -> std::result::Result<(), String> {
        let (succeeded, text) = self.run(args)?;
        if succeeded != succeeds || !text.contains(says) {
            return Err(format!(
                concat!(
                    "`",
                    env!("CLI"),
                    " {}` {} and said {text:?}, where it should have {} saying {says:?}"
                ),
                args.join(" "),
                if succeeded { "succeeded" } else { "failed" },
                if succeeds { "succeeded" } else { "failed" },
                says = says,
                text = text,
            ));
        }
        Ok(())
    }
}
