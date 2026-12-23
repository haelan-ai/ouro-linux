// SPDX-License-Identifier: MPL-2.0

//! Steps a person takes on a release. The harness uses the release CLI
//! with an isolated home. Faults on a disk or stamp remain lab work.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
};

use crate::{Result, ceremony, exec, root, terminal::run_organization, version, work};

/// Build and use the same named executable that the release target ships.
/// A smoke boot uses the executable already built beside that release.
pub(super) fn cli() -> std::result::Result<PathBuf, String> {
    static PROGRAM: OnceLock<std::result::Result<PathBuf, String>> = OnceLock::new();
    PROGRAM
        .get_or_init(|| {
            if let Some(file) = std::env::var_os("XTASK_RELEASE_CLI") {
                let file = PathBuf::from(file);
                return file
                    .is_file()
                    .then_some(file)
                    .ok_or_else(|| "the release CLI is missing".to_owned());
            }
            let folder = crate::shipping::folder();
            let output = Command::new("make")
                .current_dir(root())
                .args(["-s", "--no-print-directory", "release-cli"])
                .arg(format!("VERSION={}", version()?))
                .arg(format!("RELEASES={}", folder.display()))
                .stderr(Stdio::inherit())
                .output()
                .map_err(|why| format!("building the release CLI: {why}"))?;
            if !output.status.success() {
                return Err(format!("building the release CLI: {}", output.status));
            }
            let name = String::from_utf8(output.stdout).map_err(|why| why.to_string())?;
            let path = PathBuf::from(name.trim());
            if path.parent() != Some(folder.as_path()) || !path.is_file() {
                return Err(format!("no release CLI at {}", path.display()));
            }
            Ok(path)
        })
        .clone()
}

/// All the files in this home are the run's, including the extensions
/// filed for the next stamp. No credentials, node or signer from outside.
pub(super) fn command() -> Result<Command> {
    let home = work().join("release-home");
    let mut command = Command::new(cli()?);
    fs::create_dir_all(&home)?;
    fs::create_dir_all(work().join("releases"))?;
    run_organization(&home)?;
    command
        .current_dir(&home)
        .env("HOME", &home)
        .env(host::variable("HOME"), &home)
        .env_remove(host::variable("ORGANIZATION"))
        .env_remove(host::variable("SIGNER"))
        .env_remove(host::variable("CREDENTIALS"))
        .env_remove(host::variable("NODE"))
        .stdin(Stdio::null());
    Ok(command)
}

pub(super) fn pack(dir: &Path) -> Result<release::layout::Extension> {
    ceremony::ready()?;
    let dir = dir.canonicalize()?;
    let name = dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("image needs a name")?;
    let file = work().join("packed").join(format!("{name}.tar"));
    fs::create_dir_all(file.parent().ok_or("image needs a folder")?)?;
    exec(command()?.args(["extension", "pack"]).arg(&dir).arg(&file))?;
    exec(command()?.args(["extension", "add"]).arg(&file))?;
    let filed = work()
        .join("release-home/extensions")
        .join(file.file_name().ok_or("missing image name")?);
    if fs::read(&file)? != fs::read(&filed)? {
        return Err(format!("{} differs from the filed extension", file.display()).into());
    }
    Ok(host::extension::read(&filed)?)
}

/// Stamp the release with the exact images just filed by extension add.
pub(super) fn stamp(
    generic: &Path,
    stamped: &Path,
    extensions: &[release::layout::Extension],
) -> Result {
    let mut command = command()?;
    command.args(["release", "stamp", "--organization", "run", "--yes"]);
    for image in extensions {
        command.arg("--extension").arg(&image.name);
    }
    exec(command.arg(generic).arg(stamped))?;
    crate::shipping::verify(generic, stamped)
}

/// Install a fresh disk using the requested organization's signer.
pub(super) fn install(
    organization: &Path,
    signer: &Path,
    release: &Path,
    disk: &Path,
    size: u64,
) -> Result {
    if !size.is_multiple_of(1 << 20) {
        return Err(format!("the disk size {size} isn't a whole number of MiB").into());
    }
    exec(
        command()?
            .args(["node", "install", "--organization"])
            .arg(organization)
            .arg("--signer")
            .arg(signer)
            .arg("--size")
            .arg(format!("{}MiB", size >> 20))
            .arg(release)
            .arg(disk),
    )
}

/// An install can first be refused at the code, then at the erase.
/// Never send an approval until this process prints the console's code.
#[derive(Clone, Copy)]
pub(super) enum Consent {
    Refuse,
    Install,
    Replace,
}

fn confirm(
    output: impl std::io::Read,
    mut input: impl std::io::Write,
    code: &str,
    consent: Consent,
) -> std::io::Result<()> {
    use std::io::{BufRead, BufReader, Error};
    let mut output = BufReader::new(output);
    let mut prompt = Vec::new();
    loop {
        let n = output.read_until(b':', &mut prompt)?;
        if n == 0 || prompt.len() > 8192 {
            return Err(Error::other("the CLI didn't ask to confirm the code"));
        }
        if prompt.ends_with(b"Type yes to install:") {
            break;
        }
    }
    let prompt = String::from_utf8_lossy(&prompt);
    let shown = prompt
        .split_once(" presents the code\n\n")
        .and_then(|(_, tail)| tail.split_once("\n\n"));
    if code.is_empty() || shown.map(|(value, _)| value.trim()) != Some(code) {
        return Err(Error::other("the install code differs from the console"));
    }
    // The final yes acknowledges a possible prerequisite warning. It
    // cannot confirm erasure, which requires the separate word erase.
    let answer = match consent {
        Consent::Refuse => "no\n",
        Consent::Install => "yes\nyes\n",
        Consent::Replace => "yes\nerase\nyes\n",
    };
    input.write_all(answer.as_bytes())?;
    drop(input);
    std::io::copy(&mut output, &mut std::io::sink())?;
    Ok(())
}

pub(super) fn install_over(
    address: &str,
    code: &str,
    disk: &str,
    consent: Consent,
    state: Option<u64>,
) -> std::result::Result<(), String> {
    use std::{io::Read, sync::mpsc, thread};
    crate::credentials::signer().map_err(|err| err.to_string())?;
    let mut command = command().map_err(|err| err.to_string())?;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let config = work().join(format!("network-install-{id}.yaml"));
    fs::write(&config, host::install::DEFAULT_CONFIG).map_err(|err| err.to_string())?;
    command
        .args([
            "node",
            "install",
            "--organization",
            "run",
            "--node",
            address,
            "--config",
        ])
        .arg(config)
        .arg("--signer")
        .arg(crate::credentials::signer_path());
    if let Some(size) = state {
        command
            .arg("--state-size")
            .arg(format!("{}MiB", size >> 20));
    }
    let mut child = command
        .arg(crate::image::Image::Boot.release(true))
        .arg(disk)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| err.to_string())?;
    let input = child.stdin.take().expect("piped stdin");
    let output = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let errors = thread::spawn(move || {
        let mut text = String::new();
        stderr.read_to_string(&mut text).map(|_| text)
    });
    let code = code.to_owned();
    let (done, reply) = mpsc::channel();
    let reader = thread::spawn(move || {
        let _ = done.send(confirm(output, input, &code, consent));
    });
    let confirmed = reply
        .recv_timeout(crate::scenarios::TRIAL_TIMEOUT)
        .map_err(|err| format!("waiting for the install: {err}"))
        .and_then(|result| result.map_err(|err| err.to_string()));
    if confirmed.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|err| err.to_string())?;
    reader
        .join()
        .map_err(|_| "reading the install prompt failed")?;
    let errors = errors
        .join()
        .map_err(|_| "reading the install errors failed")?
        .map_err(|err| err.to_string())?;
    confirmed.map_err(|why| format!("{why} ({status}): {errors}"))?;
    if !status.success() {
        return Err(format!("{status}: {errors}"));
    }
    Ok(())
}

/// Start a release transfer for the test admin. Keep a separate CLI home
/// per forwarded port so concurrent machines cannot share a node pin.
fn transfer(port: u16, operation: &str, file: &Path) -> std::result::Result<Command, String> {
    crate::credentials::admin().map_err(|err| err.to_string())?;
    let home = work().join(format!("transfer-{port}"));
    fs::create_dir_all(&home).map_err(|err| err.to_string())?;
    let tool = crate::terminal::Tool {
        program: cli()?,
        home,
        endpoint: Some((
            format!("127.0.0.1:{port}"),
            crate::credentials::admin_path()
                .to_string_lossy()
                .into_owned(),
        )),
        organization: crate::terminal::Organization::Run,
    };
    tool.command(&[operation, &file.to_string_lossy()])
}

pub(super) fn send(port: u16, file: &Path) -> std::result::Result<(), String> {
    sent(transfer(port, "upgrade", file)?)
}

/// Two fault injections require reaching the receiver with bytes that a
/// production client now rejects. Require the CLI to refuse the specimen
/// for the intended reason first. Then exercise the node independently
/// through the authenticated transport, with the original signed evidence.
/// No production command can disable local verification.
pub(super) fn damaged(port: u16, file: &Path, reason: &str) -> std::result::Result<(), String> {
    match send(port, file) {
        Err(why) if why.contains("local release verification failed") && why.contains(reason) => {}
        other => {
            return Err(format!(
                "the CLI should have refused {reason:?}, got {other:?}"
            ));
        }
    }
    let release = host::upgrade::read(file)?;
    let credentials = crate::credentials::admin().map_err(|err| err.to_string())?;
    let mut client = store::client::Client::connect_tls(
        &format!("127.0.0.1:{port}"),
        &credentials,
        Some(crate::scenarios::TRIAL_TIMEOUT),
    )
    .map_err(|err| err.to_string())?;
    let extensions = release
        .extensions
        .into_iter()
        .map(|(name, bytes)| store::client::Extension {
            name,
            size: bytes.len() as u64,
            bytes: Box::new(std::io::Cursor::new(bytes)),
        })
        .collect();
    client
        .upgrade_with_extensions(
            &release.boot[..],
            release.boot.len() as u64,
            &release.manifest,
            &release.signature,
            release.certificate.as_deref(),
            release
                .stamp
                .as_ref()
                .map(|stamp| (&stamp.text[..], &stamp.signature[..])),
            extensions,
        )
        .map(drop)
        .map_err(|err| err.to_string())
}

/// A boot in the lab ends when the machine reboots. The next boot
/// generally has a different forwarded port. Read the CLI's acknowledgment
/// including the node's answer ID, then stop following on the old port.
/// Each scenario still checks the actual trial and its outcome.
pub(super) fn sent(mut command: Command) -> std::result::Result<(), String> {
    use std::io::{BufRead, BufReader, Read};
    use std::{sync::mpsc, thread};

    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| err.to_string())?;
    let stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let errors = thread::spawn(move || {
        let mut text = String::new();
        stderr.read_to_string(&mut text).map(|_| text)
    });
    let (done, reply) = mpsc::channel();
    let reader = thread::spawn(move || {
        let mut text = String::new();
        for line in BufReader::new(stdout).lines() {
            let line = match line {
                Ok(line) => line,
                Err(err) => {
                    let _ = done.send(Err(err.to_string()));
                    return;
                }
            };
            if let Some(id) = answer_id(&line) {
                let _ = done.send(Ok(id.to_owned()));
                return;
            }
            text.push_str(&line);
            text.push('\n');
        }
        let _ = done.send(Err(format!("no upgrade acknowledgment: {text}")));
    });
    let answer = reply
        .recv_timeout(crate::scenarios::TRIAL_TIMEOUT)
        .unwrap_or_else(|err| Err(format!("waiting for the upgrade acknowledgment: {err}")));
    let _ = child.kill();
    let status = child.wait().map_err(|err| err.to_string())?;
    reader
        .join()
        .map_err(|_| "reading the upgrade acknowledgment failed")?;
    let errors = errors
        .join()
        .map_err(|_| "reading the upgrade errors failed")?
        .map_err(|err| err.to_string())?;
    let id = answer.map_err(|why| format!("{why} ({status}): {errors}"))?;
    println!("xtask: the node accepted the upgrade as boot.Upgrade.v1.action/{id}");
    Ok(())
}

pub(super) fn answer_id(line: &str) -> Option<&str> {
    line.strip_prefix("asked: boot.Upgrade.v1.action/")
        .or_else(|| line.strip_prefix("asked: the node answers in boot.Upgrade.v1.result/"))
        .filter(|id| !id.is_empty() && !id.contains('/') && !id.contains(char::is_whitespace))
}

fn staged_hash(line: &str) -> Option<&str> {
    let (hash, _) = line.strip_prefix("staged ")?.split_once(';')?;
    let digest = hash.strip_prefix("sha256:")?;
    (digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hash)
}

pub(super) fn stage(port: u16, file: &Path) -> std::result::Result<String, String> {
    let output = transfer(port, "stage", file)?
        .output()
        .map_err(|err| err.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "staging the release: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .lines()
        .find_map(staged_hash)
        .map(str::to_owned)
        .ok_or_else(|| format!("the CLI didn't report the staged hash: {stdout}"))
}

pub(super) fn upgrade(port: u16, file: &Path) -> Result {
    exec(&mut transfer(port, "upgrade", file)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_install_requires_the_exact_console_code_before_answering() {
        let prompt = "The node at 127.0.0.1:8888 presents the code\n\n    AB-CD\n\nIs it the code the node's console shows? Type yes to install: ";
        for code in ["", "AB", "AB-CE", "127.0.0.1:8888"] {
            let mut sent = Vec::new();
            assert!(confirm(prompt.as_bytes(), &mut sent, code, Consent::Replace).is_err());
            assert!(sent.is_empty());
        }
        for (consent, answer) in [
            (Consent::Refuse, "no\n"),
            (Consent::Install, "yes\nyes\n"),
            (Consent::Replace, "yes\nerase\nyes\n"),
        ] {
            let mut sent = Vec::new();
            confirm(prompt.as_bytes(), &mut sent, "AB-CD", consent).unwrap();
            assert_eq!(sent, answer.as_bytes());
        }
    }

    #[test]
    fn an_upload_is_not_an_accepted_upgrade() {
        assert_eq!(
            answer_id("asked: boot.Upgrade.v1.action/123.4"),
            Some("123.4")
        );
        assert!(answer_id("asked: boot.Upgrade.v1.action/").is_none());
        assert!(answer_id("asked: boot.Upgrade.v1.action/wrong/123").is_none());
        assert!(answer_id("uploading 20 of 20 MiB (100 %)").is_none());
        assert!(answer_id("asked: the node answers in boot.Upgrade.v1.result/").is_none());
        assert!(answer_id("refused: boot.Upgrade.v1.result/123.4").is_none());
        assert_eq!(
            answer_id("asked: the node answers in boot.Upgrade.v1.result/123.4"),
            Some("123.4")
        );
    }

    #[test]
    fn only_a_complete_staged_image_hash_identifies_the_release() {
        let hash = format!("sha256:{}", "ab".repeat(32));
        assert_eq!(
            staged_hash(&format!("staged {hash}; ready")),
            Some(hash.as_str())
        );
        assert!(staged_hash("staged sha256:ab; ready").is_none());
        assert!(staged_hash(&format!("staged {hash}ab; ready")).is_none());
    }
}
