// SPDX-License-Identifier: MPL-2.0

//! Build the distribution and exercise it from the host. Start at `main` and
//! follow the task named by the Makefile.

mod bench;
mod boundary;
mod ceremony;
mod credentials;
mod extension_test;
mod extensions;
mod handoff;
mod image;
mod interactive;
mod kernel;
mod layers;
mod models;
mod probes;
mod scenarios;
mod secureboot;
mod shipping;
mod stamp;
mod terminal;
mod wants;

#[cfg(test)]
mod tests;

use image::Image;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::OnceLock;
use std::{env, fs};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Target triple for everything that runs on the machine.
const TARGET: &str = "aarch64-unknown-linux-musl";

const USAGE: &str = "\
usage: cargo xtask <task>

XTASK_WORK=<dir> keeps a task's keys, the images stamped with them, their
releases and its disks in <dir> instead of target (run's: target/run).

tasks:
  prepare-release, check-release, sign-release
             prepare a board without keys, check it, or sign it with the
             named project from a trusted checkout (see tools/Makefile)
  kernel     build the kernel, with boot's initramfs inside, into target/kernel
  programs   build init and the test programs for the machine
  initramfs  pack them into target/initramfs.cpio
  smoke [disk]
             the smoke test: the try scenario alone, in target/run; or,
             given a disk `make node` installed, boot it and check it
  run [scenario...]
             build everything, boot it in QEMU and check the console, then
             run each scenario (or those named) side by side on copies of
             that node; --list lists them. Its own keys, images and disks
             are in target/run
  boot [disk]
             boot without the test programs and keep running, with apid
             forwarded to 127.0.0.1:50000; Ctrl-A X stops it. Given a disk
             `cli node install` wrote, boot that, as it is
  try        boot's image on a throwaway disk, apid on a free port, leaving
             boot's own disk alone; Ctrl-A X stops it
  jetson     build boot's programs for the Jetson Orin Nano developer kit
             and the CUDA extension, and write target/jetson-disk.img, to
             copy onto its NVMe: `board jetson`
  board <name>
             build boot's programs for the board src/machine/boards/<name> describes,
             with its extensions, and write target/<name>-disk.img, to copy
             onto its disk, and target/<name>.efi, its signed image alone,
             for firmware that boots it over the network
  upgrade [file]
             upgrade the machine `boot` runs, over apid, to `file`, or to a
             fresh build of `boot`'s image
  linux-tests
             run the tests that need Linux's kernel, such as LUKS2 and
             dm-crypt's, in a container, with cryptsetup to check against
  extension-test <directory> <driver> <scenario>...
             pack and sign an extension for the test node and run each
             named scenario on a fresh copy after the first boot
  cuda <board>
             build only the board's unsigned CUDA extension and helper
  extension <name>
             build the extension <name> (such as cuda, from src/inference/cuda) into
             target/extensions/<name>: its EROFS image, dm-verity tree and
             root hash
  models [[--document | --check] name | --experts]
             fetch the test model into target/models, checked against its
             pinned SHA-256, and write it as GGUF; or the published model
             `name` (smollm2-135m, smollm2-1.7b, llama3.2-3b); with --document, print
             the inference.Model.v1.configuration document a node fetches it by; with --check,
             compare token IDs, layer residuals and logits with pinned llama.cpp;
             with --experts, write a tiny mixture of experts in Q8_0, random
             weights and the test model's tokenizer, to check the GPU's
             experts against the CPU's: target/models/experts.gguf";

fn main() -> ExitCode {
    let result = match env::args().nth(1).as_deref() {
        Some(task @ ("prepare-release" | "check-release" | "sign-release")) => handoff::run(task),
        Some("kernel") => image::initramfs(Image::Boot)
            .and_then(|initramfs| kernel::kernel(Image::Boot, &initramfs))
            .map(drop),
        // Each product folder to hold the tree apart from, named.
        Some("boundary") => {
            boundary::check(&env::args().skip(2).map(PathBuf::from).collect::<Vec<_>>())
        }
        Some("layers") => layers::check(),
        Some("wants") => wants::check(),
        Some("programs") => image::programs().map(drop),
        Some("initramfs") => shipping::lab_keys()
            .and_then(|()| image::initramfs(Image::Run))
            .map(drop),
        Some("extension-test") => {
            if env::var_os("XTASK_WORK").is_none() {
                let _ = WORK.set(root().join("target/run"));
            }
            extension_test::run(&env::args().skip(2).collect::<Vec<_>>())
        }
        Some("run") => {
            if env::var_os("XTASK_WORK").is_none() {
                let _ = WORK.set(root().join("target/run"));
            }
            scenarios::run(&env::args().skip(2).collect::<Vec<_>>())
        }
        Some("smoke") => {
            if env::var_os("XTASK_WORK").is_none() {
                let _ = WORK.set(root().join("target/run"));
            }
            match (env::args().nth(2), env::args().nth(3)) {
                (Some(disk), Some(release)) => {
                    scenarios::smoke_installed(Path::new(&disk), Path::new(&release))
                }
                (Some(_), None) => Err(
                    "cargo xtask smoke <disk> <stamped release>: name the release the disk holds"
                        .into(),
                ),
                _ => scenarios::smoke(),
            }
        }
        Some("boot") => match env::args().nth(2) {
            Some(disk) => interactive::boot_installed(Path::new(&disk)),
            None => interactive::boot(),
        },
        Some("try") => interactive::try_image(),
        Some("jetson") => image::board_command("jetson", env::args().skip(2).collect()),
        Some("board") => match env::args().nth(2) {
            Some(name) if !name.starts_with('-') => {
                image::board_command(&name, env::args().skip(3).collect())
            }
            _ => Err("usage: cargo xtask board <name>".into()),
        },
        Some("upgrade") => interactive::upgrade(env::args().nth(2).map(PathBuf::from)),
        Some("linux-tests") => linux_tests(),
        Some("probes") => probes::build(),
        Some("cuda") => match env::args().skip(2).collect::<Vec<_>>().as_slice() {
            [board, option, hash] if board == "spark" && option == "--check-benchmark" => {
                extensions::check_reference(hash).and_then(|()| {
                    if let Some(name) = env::var_os("BENCHMARK_NODE") {
                        let name = name.to_str().ok_or("expected a node name")?;
                        let (org, filed) = host::nodes::find(name)?;
                        let note = host::drill::Note::path(&org, &filed.serial);
                        if host::drill::Note::read(&note)?.is_some() {
                            return Err(format!("{name} still has a drill note").into());
                        }
                        eprintln!("{name}: no local drill note");
                    }
                    Ok(())
                })
            }
            [board, option] if board == "spark" && option == "--benchmark" => {
                extensions::benchmark()
            }
            [board] => image::cuda_variant(board).and_then(|variant| {
                let hash = extensions::build("cuda", Some(variant))?;
                eprintln!(
                    "xtask: {}: root hash {hash}",
                    extensions::dir("cuda", Some(variant)).display()
                );
                Ok(())
            }),
            _ => Err("usage: cargo xtask cuda <board>".into()),
        },
        Some("extension") => match env::args().nth(2) {
            Some(name) => extensions::build(&name, None).map(|hash| {
                eprintln!(
                    "xtask: {}: root hash {hash}",
                    extensions::dir(&name, None).display()
                )
            }),
            None => Err("which extension? such as cuda".into()),
        },
        Some("models") => match (env::args().nth(2).as_deref(), env::args().nth(3)) {
            (Some("--test-copy"), _) => match &env::args_os().skip(3).collect::<Vec<_>>()[..] {
                [source, copy] => models::test_copy(Path::new(source), Path::new(copy)),
                _ => Err("models --test-copy needs the original and a new disk path".into()),
            },
            (Some("--document"), Some(name)) => {
                models::document(&name).map(|document| print!("{document}"))
            }
            (Some("--check"), Some(name)) => models::check(&name),
            (Some("--experts"), _) => {
                models::experts().map(|path| eprintln!("xtask: {}", path.display()))
            }
            (Some("--hybrid"), check) => models::hybrid().and_then(|path| {
                eprintln!("xtask: {}", path.display());
                match check.as_deref() {
                    Some("--check") => models::check_file(&path, "hybrid"),
                    _ => Ok(()),
                }
            }),
            (None, _) => models::ready().map(|path| eprintln!("xtask: {}", path.display())),
            (Some(name), _) => {
                models::download(name).map(|path| eprintln!("xtask: {}", path.display()))
            }
        },
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("xtask: {err}");
            ExitCode::FAILURE
        }
    }
}

/// A prebuilt release tool reviews the signing computer's checkout.
static REVIEW_ROOT: OnceLock<PathBuf> = OnceLock::new();

/// The workspace root.
fn root() -> &'static Path {
    if let Some(root) = REVIEW_ROOT.get() {
        return root;
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("xtask lives in tools/, in the workspace root")
}

/// Where a task keeps everything that hangs on its keys: the ceremony, the
/// credentials and test signer it issues, the images stamped with it, their
/// releases, and the disks enrolled with them. `XTASK_WORK` names it; else
/// `run` keeps its own, `target/run`, so a run never makes or reads the
/// keys a developer's node boots with, and every other task uses `target`.
static WORK: OnceLock<PathBuf> = OnceLock::new();

/// The work directory, as `WORK` says.
fn work() -> &'static Path {
    WORK.get_or_init(|| {
        let dir = match env::var_os("XTASK_WORK") {
            Some(dir) => root().join(dir),
            None => root().join("target"),
        };
        // Made the first time a task asks, as a new environment's is.
        let _ = fs::create_dir_all(&dir);
        dir
    })
}

/// The version a release is named by: make's `VERSION` (`XTASK_VERSION`),
/// else what `tools/version`, its one definition, says: git describe of
/// the newest `v` tag, or `dev-` and the commit's start before one, each
/// with `-dirty` for changes not committed. Fails when neither gives one.
fn version() -> std::result::Result<String, String> {
    // The version make names the release by (`VERSION`), when make runs
    // the build; else the one definition it reads that from,
    // `tools/version`.
    if let Some(version) = env::var_os("XTASK_VERSION").filter(|version| !version.is_empty()) {
        return Ok(version.to_string_lossy().into_owned());
    }
    let output = Command::new(root().join("tools/version"))
        .output()
        .map_err(|err| format!("running tools/version: {err}"))?;
    let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() || version.is_empty() {
        return Err("tools/version gave no version".to_owned());
    }
    Ok(version)
}

/// The crates whose tests need Linux: luks, its kernel's crypto sockets
/// and device mapper; trust and boot, which build only for the node.
const LINUX_TESTS: [&str; 5] = ["luks", "trust", "boot", "syscall", "node"];

/// Builds the Linux-only tests for the machine's target and runs each in
/// the tools' container, privileged, so it has loop devices and the device
/// mapper, with cryptsetup beside them to check against.
fn linux_tests() -> Result {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = Command::new(cargo);
    build
        .current_dir(root())
        .args(["test", "--no-run", "--release", "--target", TARGET]);
    for package in LINUX_TESTS {
        build.args(["--package", package]);
    }
    let built = build
        .args(["--message-format", "json"])
        .stderr(Stdio::inherit())
        .output()?;
    if !built.status.success() {
        return Err("building the Linux tests failed".into());
    }
    // Each test executable cargo made, from its JSON messages.
    let executables: Vec<String> = String::from_utf8_lossy(&built.stdout)
        .lines()
        .filter(|line| line.contains(r#""reason":"compiler-artifact""#))
        .filter_map(|line| {
            let start = line.find(r#""executable":""#)? + r#""executable":""#.len();
            let end = start + line[start..].find('"')?;
            Some(line[start..end].to_owned())
        })
        .collect();
    for executable in executables {
        let inside = Path::new(&executable)
            .strip_prefix(root().join("target"))
            .map_err(|_| format!("{executable} is not under target/"))?;
        secureboot::container(&format!("target/{} --test-threads=1", inside.display()))?;
    }
    Ok(())
}

/// Runs a command, failing if it cannot start or exits unsuccessfully.
fn exec(command: &mut Command) -> Result {
    let program = command.get_program().to_string_lossy().into_owned();
    let status = command
        .status()
        .map_err(|err| format!("{program}: {err}"))?;

    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} exited with {status}").into())
    }
}
