// SPDX-License-Identifier: MPL-2.0

//! Extensions: read-only images that add to an OS release, each built from
//! `<folder>/<name>/Dockerfile` into `target/extensions/<name>`: the
//! EROFS image, its dm-verity hash tree and the tree's root hash, which
//! the release pins.
//!
//! An extension can carry programs of ours that run on what it brings, as
//! the CUDA extension's GPU helper runs on its glibc. Those are built for
//! glibc (`aarch64-unknown-linux-gnu`) in the official Rust image, on the
//! same Debian release as the extension's glibc, linked against the
//! libraries its Dockerfile's `libraries` stage gives, and handed to its
//! build as the context `programs`.

use std::{fs, path::PathBuf, process::Command};

use crate::{Result, root};

/// The programs each extension carries, by package, built for its glibc.
const PROGRAMS: &[(&str, &[&str])] = &[("cuda", &["gpu"])];

/// Extension builds are kept with the inference service. Other Dockerfiles,
/// such as the one that builds the kernel, have no extension interface.
const SOURCES: &str = "src/inference";

pub fn source(name: &str) -> Option<PathBuf> {
    let source = root().join(SOURCES).join(name);
    source.join("Dockerfile").is_file().then_some(source)
}

/// Rust 1.92.0, as rust-toolchain.toml, on Debian trixie, as the
/// extensions' glibc.
const RUST: &str = "rust:1.92.0-slim-trixie@sha256:bf3368a992915f128293ac76917ab6e561e4dda883273c8f5c9f6f8ea37a378e";

/// A build of an extension other than its own: Docker build arguments,
/// `KEY=VALUE`, such as the fixture's `CHECK`, and the folder under
/// `target/extensions` it goes to, so its own build stays as it is.
pub struct Variant {
    pub label: &'static str,
    pub args: &'static [&'static str],
}

/// Builds the extension `name`, as `variant` says or as itself, and
/// returns its root hash.
pub fn build(name: &str, variant: Option<&Variant>) -> Result<String> {
    let Some(source) = source(name) else {
        return Err(
            format!("there's no extension {name}: no {name}/Dockerfile in {SOURCES}").into(),
        );
    };
    // One build of an extension at a time, whatever work directory asks:
    // its output is shared, and one build removing it while another's
    // export writes there fails both. Held until this one is done.
    let locks = root().join("target/extensions");
    fs::create_dir_all(&locks)?;
    let lock = fs::File::create(locks.join(format!("{name}.lock")))?;
    lock.lock()?;
    let mut build = Command::new("docker");
    build.args(["buildx", "build"]);
    if let Some((_, programs)) = PROGRAMS.iter().find(|(extension, _)| *extension == name) {
        let work = root()
            .join("target/extensions")
            .join(format!("{name}.build"));
        let _ = fs::remove_dir_all(&work);
        let libraries = work.join("libraries");
        let mut libraries_build = Command::new("docker");
        libraries_build.args(["buildx", "build", "--target", "libraries"]);
        // The libraries of the variant being built: its driver's libcuda.
        for arg in variant.map_or(&[][..], |variant| variant.args) {
            libraries_build.args(["--build-arg", arg]);
        }
        let status = libraries_build
            .arg("--output")
            .arg(format!("type=local,dest={}", libraries.display()))
            .arg(&source)
            .status()?;
        if !status.success() {
            return Err(format!("building the {name} extension's libraries failed").into());
        }
        let built = work.join("programs");
        fs::create_dir_all(&built)?;
        for program in *programs {
            compile(program, name)?;
            fs::copy(
                root()
                    .join("target/gnu/aarch64-unknown-linux-gnu/release")
                    .join(program),
                built.join(program),
            )?;
        }
        build
            .arg("--build-context")
            .arg(format!("programs={}", built.display()));
    }
    for arg in variant.map_or(&[][..], |variant| variant.args) {
        build.args(["--build-arg", arg]);
    }
    let out = dir(name, variant);
    let _ = fs::remove_dir_all(&out);
    let status = build
        .arg("--output")
        .arg(format!("type=local,dest={}", out.display()))
        .arg(&source)
        .status()?;
    if !status.success() {
        return Err(format!("building the {name} extension failed").into());
    }
    let hash = fs::read_to_string(out.join(format!("{name}.roothash")))?;
    Ok(hash.trim().to_owned())
}

/// Builds the extension `name` and returns its pin, as a boot image that
/// carries it holds it at `/etc/extensions/<name>`, for the volume plugin
/// to find and open it by: its tree's root hash and its image's length.
/// The hash (SHA-256), the block sizes (4096) and the salt (none) are the
/// same for every extension, fixed by how each is built, so the pin
/// doesn't say them.
pub fn pin(name: &str, variant: Option<&Variant>) -> Result<Vec<u8>> {
    let hash = build(name, variant)?;
    let size = fs::metadata(dir(name, variant).join(format!("{name}.erofs")))?.len();
    Ok(format!("hash: {hash}\nsize: {size}\n").into_bytes())
}

/// The extension `name`, as built, as it goes on an extensions partition
/// and in a release: its EROFS image, zeros to the next 4096-byte block,
/// then its dm-verity hash tree.
pub fn partition(name: &str, variant: Option<&Variant>) -> Result<Vec<u8>> {
    let dir = dir(name, variant);
    let mut bytes = fs::read(dir.join(format!("{name}.erofs")))?;
    bytes.resize(bytes.len().next_multiple_of(4096), 0);
    bytes.extend(fs::read(dir.join(format!("{name}.verity")))?);
    Ok(bytes)
}

/// Each file in the extension `name`, as built: its path on the node,
/// under `/extensions/<name>`, and its SHA-256 in hex, in path order, as
/// the build listed them (`<name>.files`, `sha256sum`'s lines), for the
/// release manifest to name every file IMA may measure from it.
pub fn files(name: &str, variant: Option<&Variant>) -> Result<Vec<(String, String)>> {
    let listed = fs::read_to_string(dir(name, variant).join(format!("{name}.files")))?;
    listed
        .lines()
        .map(|line| -> Result<(String, String)> {
            // `sha256sum` escapes a name it can't print plainly, and marks
            // the line with a backslash: no extension file is named so.
            let (hash, path) = line
                .split_once("  ./")
                .filter(|(hash, path)| {
                    hash.len() == 64
                        && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
                        && !path.contains(char::is_whitespace)
                })
                .ok_or_else(|| format!("{name}.files has a line that isn't a file: {line:?}"))?;
            Ok((
                format!("/extensions/{name}/{path}"),
                hash.to_ascii_lowercase(),
            ))
        })
        .collect()
}

/// Builds `package` for glibc in the Rust image, linked against the
/// extension's libraries, into `target/gnu`.
fn compile(package: &str, extension: &str) -> Result<()> {
    let libraries = format!("/w/target/extensions/{extension}.build/libraries");
    // Keep the same sibling relationship Cargo resolves on the host.
    // Only Linux's workspace writes build products in this container.
    let portable = root().join("../ouro").canonicalize()?;
    let status = Command::new("docker")
        .args(["run", "--rm", "-v"])
        .arg(format!("{}:/w", root().display()))
        .arg("-v")
        .arg(format!("{}:/ouro:ro", portable.display()))
        .args(["-w", "/w", "-e", "RUSTUP_TOOLCHAIN=1.92.0"])
        .args(["-e", "CARGO_TARGET_DIR=/w/target/gnu"])
        .arg("-e")
        .arg(format!(
            "RUSTFLAGS=-L {libraries} -C link-arg=-Wl,-rpath-link,{libraries}"
        ))
        .args(["-v", "cargo-registry:/usr/local/cargo/registry"])
        .arg(RUST)
        .args(["cargo", "build", "--locked", "--release", "-p", package])
        .args(["--target", "aarch64-unknown-linux-gnu"])
        .status()?;
    if !status.success() {
        return Err(format!("building {package} for the {extension} extension failed").into());
    }
    Ok(())
}

/// Where the extension `name` is built: `target/extensions/<name>`, or a
/// variant's in its own folder there.
pub fn dir(name: &str, variant: Option<&Variant>) -> PathBuf {
    let extensions = root().join("target/extensions");
    match variant {
        Some(variant) => extensions.join(variant.label).join(name),
        None => extensions.join(name),
    }
}
