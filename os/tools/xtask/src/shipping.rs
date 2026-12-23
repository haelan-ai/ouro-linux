// SPDX-License-Identifier: MPL-2.0

//! The test bench consumes make release's named, project-signed images.
//! Never trust a successful build as evidence of what reached the disk.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::{Result, bench, ceremony, exec, image::Image, root, version, work};

/// A test signer belongs only to the disposable run. In particular, an
/// environment inherited from a board build cannot choose its authorities.
pub(super) fn lab_keys() -> Result {
    for name in ["XTASK_CEREMONY", "XTASK_PROJECT"] {
        if std::env::var_os(name).is_some() {
            return Err(
                format!("the test lab uses its own keys: unset {name} for this run").into(),
            );
        }
    }
    Ok(())
}

/// Compare the boot archive itself with the board's public declarations.
/// Do this before the project signs it and on reuse, including a cached build.
pub(super) fn base_only(image: &[u8], board: &str) -> Result {
    use std::collections::BTreeSet;
    if release::file(image, "etc/node/signer").is_some() {
        return Err("a release cannot carry a test config signer".into());
    }
    let expected = crate::image::base(board)?
        .into_iter()
        .map(|p| p.path)
        .collect::<BTreeSet<_>>();
    // The archive includes directory entries. Only an empty parent of
    // a declared program is a directory here. An empty executable fails.
    let mut actual = BTreeSet::new();
    for (name, data) in release::files(image, "bin/") {
        let path = format!("/{name}");
        if data.is_empty() {
            let prefix = format!("{path}/");
            if expected.iter().any(|program| program.starts_with(&prefix)) {
                continue;
            }
            return Err(format!("the release contains an empty program {path}").into());
        }
        actual.insert(path);
    }
    if actual != expected || expected.is_empty() {
        let missing: Vec<_> = expected.difference(&actual).collect();
        let unexpected: Vec<_> = actual.difference(&expected).collect();
        return Err(format!("the base programs differ from the board's declarations: missing {missing:?}, unexpected {unexpected:?}").into());
    }
    Ok(())
}

pub(super) fn folder() -> PathBuf {
    work().join("product/releases")
}

/// Build exactly the boards requested. The target also supplies the CLI
/// for the stamped copies. Keep products apart from lab artifacts.
pub(super) fn build(boards: &[&str]) -> Result {
    build_in(boards, &folder(), None)
}

fn build_in(boards: &[&str], dest: &Path, note: Option<&str>) -> Result {
    ceremony::ready()?;
    let project = ceremony::development_project();
    let cli = bench::cli()?;
    let before = attest::sha256(&fs::read(&cli)?);
    let mut make = Command::new("make");
    make.current_dir(root())
        .arg("release")
        .arg(format!("PROJECT={}", project.dir.display()))
        .arg(format!("RELEASES={}", dest.display()))
        .arg(format!("VERSION={}", version()?))
        .arg(format!("BOARDS={}", boards.join(" ")));
    if let Some(note) = note {
        make.env("XTASK_NOTE", note);
    }
    exec(&mut make)?;
    let shipped = dest.join(cli.file_name().ok_or("missing CLI name")?);
    same(&before, &fs::read(&shipped)?, "CLI")?;
    Ok(())
}

fn same(expected: &[u8; 32], bytes: &[u8], what: &str) -> Result {
    let held = attest::sha256(bytes);
    if &held != expected {
        return Err(format!(
            "the test {what} has sha256:{}, the release has sha256:{}",
            release::hex(&held),
            release::hex(expected)
        )
        .into());
    }
    Ok(())
}

/// Start from the tar a person receives. Compare its whole generic boot
/// image with the one the bench will stamp, including the reserved bytes.
pub(super) fn take(board: &str, image: Image) -> Result {
    copy_from(&folder(), board, image, &image.release(false))
}

/// A second release of the same board needs distinct signed content.
pub(super) fn next(image: Image, base: &Path, note: &str) -> Result<PathBuf> {
    let folder = base.join("product/releases");
    build_in(&[image.board()], &folder, Some(note))?;
    let generic = base.join("generic.tar");
    let stamped = base.join("stamped.tar");
    copy_from(&folder, image.board(), image, &generic)?;
    bench::stamp(&generic, &stamped, &[])?;
    Ok(stamped)
}

fn copy_from(folder: &Path, board: &str, image: Image, generic: &Path) -> Result {
    let named = folder.join(host::stamp::file_name(board, &version()?, None));
    let original = host::stamp::read_release(&named)?;
    if original.stamp.is_some() {
        return Err(format!("{} is already stamped", named.display()).into());
    }
    host::stamp::check_release(&ceremony::ceremony(), &original)?;
    base_only(&original.boot, &crate::image::board(board)?.0)?;
    let expected = attest::sha256(&original.boot);
    drop(original);
    fs::create_dir_all(generic.parent().ok_or("missing release folder")?)?;
    fs::copy(&named, generic)?;
    same(
        &expected,
        &host::stamp::read_release(generic)?.boot,
        "generic boot image",
    )?;
    println!(
        "xtask: {} uses {} byte for byte, boot sha256:{}",
        image.name(),
        named.display(),
        release::hex(&expected)
    );
    Ok(())
}

/// Stamping changes the organization's reserved fields and PE signature.
/// Compare the project's signed identity again after those changes.
pub(super) fn verify(generic: &Path, stamped: &Path) -> Result {
    let source = host::stamp::read_release(generic)?;
    let actual = host::stamp::read_release(stamped)?;
    if source.stamp.is_some()
        || actual.stamp.is_none()
        || source.manifest != actual.manifest
        || source.signature != actual.signature
        || host::stamp::release_hash(&source.boot)? != host::stamp::release_hash(&actual.boot)?
    {
        return Err(format!(
            "{} didn't preserve the project release {}",
            stamped.display(),
            generic.display()
        )
        .into());
    }
    Ok(())
}

/// Use this boot's pins, even when the previous boot carried a different
/// set of extensions. Change just one complete test block, never the tree.
pub(super) fn place(
    pins: &[release::Pin],
    extensions: &[(String, Vec<u8>)],
    fault: &str,
    mut write: impl FnMut(u64, &[u8], &[u8]) -> std::io::Result<()>,
) -> Result {
    const BLOCK: usize = 4096;
    if !pins.iter().any(|pin| pin.name == fault) {
        return Err(format!("the image doesn't pin {fault}").into());
    }
    for pin in pins {
        let name = &pin.name;
        let (_, bytes) = extensions
            .iter()
            .find(|(held, _)| held == name)
            .ok_or_else(|| format!("the stamped release has no image for {name}"))?;
        let size = usize::try_from(pin.size)?;
        let image = bytes
            .get(..size)
            .ok_or_else(|| format!("short image for {name}"))?;
        let tree = bytes
            .get(size.next_multiple_of(BLOCK)..)
            .filter(|tree| !tree.is_empty())
            .ok_or_else(|| format!("missing hash tree for {name}"))?;
        if name == fault {
            let mut damaged = image.to_vec();
            let block = damaged
                .chunks_exact_mut(BLOCK)
                .find(|part| part.iter().all(|b| *b == b'x'))
                .ok_or_else(|| format!("{name} has no complete test block"))?;
            block[0] ^= 1;
            write(pin.offset, &damaged, tree)?;
        } else {
            write(pin.offset, image, tree)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_board_release_cannot_carry_a_test_signer_or_an_extra_executable() {
        let (text, _) = crate::image::board("qemu").unwrap();
        let archive = |extra: Option<&str>| {
            let mut cpio = crate::image::Cpio::default();
            for parent in crate::image::packed(Image::Boot, &text).unwrap().0 {
                cpio.dir(&parent);
            }
            for program in crate::image::base(&text).unwrap() {
                cpio.file(program.path.trim_start_matches('/'), 0o755, b"program");
            }
            if let Some(extra) = extra {
                cpio.file(extra, 0o444, b"not for release");
            }
            cpio.finish()
        };
        base_only(&archive(None), &text).unwrap();
        for (entry, why) in [
            ("etc/node/signer", "test config signer"),
            ("bin/extra", "/bin/extra"),
        ] {
            let error = base_only(&archive(Some(entry)), &text)
                .unwrap_err()
                .to_string();
            assert!(error.contains(why), "{error}");
        }
    }

    #[test]
    fn a_fault_follows_its_pin_even_when_another_image_comes_first() {
        let pin = |name: &str, offset| release::Pin {
            name: name.to_owned(),
            hash: [0; 32],
            offset,
            size: 4096,
        };
        let pins = [pin("first", 0), pin("second", release::EXTENSION_ALIGNMENT)];
        let blob = |tag| [vec![b'x'; 4096], vec![tag; 4096]].concat();
        let files = [
            ("second".to_string(), blob(2)),
            ("first".to_string(), blob(1)),
        ];
        let mut written = Vec::new();
        place(&pins, &files, "second", |offset, image, tree| {
            written.push((offset, image.to_vec(), tree.to_vec()));
            Ok(())
        })
        .unwrap();
        let mut flipped = vec![b'x'; 4096];
        flipped[0] ^= 1;
        assert_eq!(
            written,
            [
                (0, vec![b'x'; 4096], vec![1; 4096]),
                (release::EXTENSION_ALIGNMENT, flipped, vec![2; 4096])
            ]
        );
        assert!(place(&pins, &files, "absent", |_, _, _| Ok(())).is_err());
        assert!(place(&pins, &files[..1], "second", |_, _, _| Ok(())).is_err());
        assert_eq!(files[0].1, blob(2));
    }

    #[test]
    fn every_byte_of_the_generic_build_counts() {
        let image = b"generic image";
        let hash = attest::sha256(image);
        same(&hash, image, "boot image").unwrap();
        for i in 0..image.len() {
            let mut changed = *image;
            changed[i] ^= 1;
            let failure = same(&hash, &changed, "boot image").unwrap_err().to_string();
            assert!(failure.contains("boot image") && failure.contains(&release::hex(&hash)));
        }
    }
}
