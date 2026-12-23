// SPDX-License-Identifier: MPL-2.0

//! eBPF probes: a plugin's in this tree, in a `probes` folder beside its
//! crate, built for BPF with
//! Rust nightly and bpf-linker in a pinned image (that folder's
//! Dockerfile), into `target/probes`, from where the image carries each
//! object at the path its plugin's declaration names (`probes=`), for the
//! loader. Nightly and bpf-linker are build tools only: nothing they make
//! runs but as BPF bytecode the kernel checks and JIT-compiles.

use std::{path::Path, process::Command};

use crate::{Result, image::declarations, root, wants};

/// The build image's tag, and the nightly it holds.
const IMAGE: &str = "probes";
const NIGHTLY: &str = "nightly-2026-12-01";

/// Builds the probes into `target/probes`.
pub fn build() -> Result {
    // Use the same inventory as the image. A program can move to any
    // depth in a system without changing where we look for its probes.
    for program in declarations(&wants::folders())? {
        let source = program.folder.join("probes");
        if source.join("Dockerfile").is_file() {
            compile(&source)?;
        }
    }
    Ok(())
}

fn compile(source: &Path) -> Result {
    let status = Command::new("docker")
        .args(["buildx", "build", "--load", "--tag", IMAGE])
        .arg(source)
        .status()?;
    if !status.success() {
        return Err("building the probes' image failed".into());
    }
    let status = Command::new("docker")
        .args(["run", "--rm", "-v"])
        .arg(format!("{}:/w", root().display()))
        .arg("-v")
        .arg(format!("{}:/probes", source.display()))
        .args(["-w", "/probes", "-e", "CARGO_TARGET_DIR=/w/target/probes"])
        .args([
            "-v",
            "cargo-registry:/usr/local/cargo/registry",
            IMAGE,
            "cargo",
        ])
        .arg(format!("+{NIGHTLY}"))
        .args(["build", "--locked", "--release"])
        .status()?;
    if !status.success() {
        return Err("building the probes failed".into());
    }
    Ok(())
}
