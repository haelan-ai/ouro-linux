// SPDX-License-Identifier: MPL-2.0

//! A builder produces the exact inputs to the normal project release.
//! Never unpack paths from a builder or accept a manifest for signing.
//! Review the same bytes we sign, against the signer's own checkout.

use crate::{REVIEW_ROOT, Result, image, image::Image, kernel, kernel::Inputs, root, shipping};
use host::ceremony::Ceremony;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::{env, fs};

fn absolute(name: &str) -> Result<PathBuf> {
    let path = PathBuf::from(env::var(name)?);
    if !path.is_absolute() {
        return Err(format!("{name} must name an absolute path").into());
    }
    Ok(path)
}

fn create(path: &Path) -> Result<fs::File> {
    Ok(fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?)
}

fn production(board: String) -> Result<Image> {
    if board.is_empty()
        || !board
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || !root().join("src/machine/boards").join(&board).is_file()
    {
        return Err("name one shipping BOARD".into());
    }
    Ok(if board == "qemu" {
        Image::Boot
    } else {
        Image::Board(board.leak())
    })
}

pub(super) fn run(task: &str) -> Result {
    REVIEW_ROOT
        .set(env::current_dir()?)
        .map_err(|_| "release workspace already chosen")?;
    for name in [
        "XTASK_CEREMONY",
        "XTASK_PROJECT",
        "XTASK_VERSION",
        "XTASK_NOTE",
        "BENCHMARK_ROOT",
    ] {
        if env::var_os(name).is_some() {
            return Err(format!("unset {name} for a release handoff").into());
        }
    }
    let image = production(env::var("BOARD")?)?;
    let path = absolute("HANDOFF")?;
    let (_, board) = image::board(image.board())?;
    let prepare = task == "prepare-release";
    let (version, epoch, time) = if prepare {
        let epoch = env::var("SOURCE_DATE_EPOCH")?;
        if env::var_os("PROJECT").is_some()
            || epoch.parse::<u64>().is_err()
            || image::source_epoch().is_some_and(|local| local != epoch)
            || path.try_exists()?
        {
            return Err("prepare needs the source epoch, a new HANDOFF and no project".into());
        }
        (
            env::var("VERSION")?,
            epoch,
            env::var("COMMIT_TIME")?.replace("  ", " "),
        )
    } else {
        (
            crate::version()?,
            image::source_epoch().ok_or("review needs the source checkout")?,
            image::commit_time()?,
        )
    };
    if [&version, &time]
        .iter()
        .any(|s| s.is_empty() || s.contains(char::is_control))
    {
        return Err("missing or invalid source version or time".into());
    }
    let header = format!(
        "unsigned release v1\n{}\n{version}\n{epoch}\n{time}\n",
        image.board()
    );
    if prepare {
        let inputs = kernel::prepare(image, &time)?;
        check(image, &inputs)?;
        let bytes = pack(&header, &inputs);
        let mut output = create(&path)?;
        output.write_all(&bytes)?;
        output.sync_all()?;
        println!(
            "{}  {}",
            release::hex(&attest::sha256(&bytes)),
            path.display()
        );
        return Ok(());
    }

    let digest = env::var("SHA256")?;
    if !path.symlink_metadata()?.is_file() {
        return Err("HANDOFF must be a regular file".into());
    }
    let inputs = unpack(&fs::read(path)?, &digest, &header, &board.extensions)?;
    check(image, &inputs)?;
    println!("checked {} {version} sha256:{digest}", image.board());
    if task == "check-release" {
        return Ok(());
    }

    // Only this explicit step reaches the project's key. The project
    // makes its own manifest, exactly as in a single-computer release.
    let project = absolute("PROJECT")?;
    if task != "sign-release" || !project.join("public/fingerprints").is_file() {
        return Err("sign-release needs an existing project".into());
    }
    let project = Ceremony::new(project);
    attest::verify_issued(&project.read("release")?, &project.release_root()?)?;
    let mut output = create(&absolute("RELEASE")?)?;
    let signed = host::stamp::release(
        &project,
        inputs.boot,
        image.name(),
        &version,
        inputs.extensions,
        inputs.files,
    )?;
    host::stamp::check_release(&project, &signed)?;
    output.write_all(&signed.write(attest::sha256))?;
    output.sync_all()?;
    Ok(())
}

/// A non-installable handoff. Lengths delimit the boot image and each
/// partition in board order. Only the extension file list follows.
fn pack(header: &str, inputs: &Inputs) -> Vec<u8> {
    let mut bytes = header.as_bytes().to_vec();
    for part in std::iter::once(&inputs.boot).chain(inputs.extensions.iter().map(|(_, b)| b)) {
        bytes.extend((part.len() as u64).to_le_bytes());
        bytes.extend(part);
    }
    for file in &inputs.files {
        bytes.extend(format!("{}  {}\n", release::hex(&file.hash), file.path).as_bytes());
    }
    bytes
}

fn unpack(bytes: &[u8], digest: &str, header: &str, names: &[String]) -> Result<Inputs> {
    if release::hex(&attest::sha256(bytes)) != digest {
        return Err("handoff differs from the supplied SHA256".into());
    }
    let mut rest = bytes
        .strip_prefix(header.as_bytes())
        .ok_or("wrong board, version or commit time")?;
    let mut part = || -> Result<Vec<u8>> {
        let length = rest.split_off(..8).ok_or("missing length")?;
        let length = usize::try_from(u64::from_le_bytes(length.try_into()?))?;
        Ok(rest.split_off(..length).ok_or("truncated image")?.to_vec())
    };
    let boot = part()?;
    let mut extensions = Vec::new();
    for name in names {
        extensions.push((name.clone(), part()?));
    }
    let mut files = Vec::new();
    for line in std::str::from_utf8(rest)?.lines() {
        let (hash, path) = line.split_once("  ").ok_or("invalid extension file list")?;
        files.push(release::File::new(path, hash).ok_or("invalid extension file")?);
    }
    Ok(Inputs {
        boot,
        extensions,
        files,
    })
}

fn check(image: Image, inputs: &Inputs) -> Result {
    let (text, board) = image::board(image.board())?;
    let boot = &inputs.boot;
    let pe = u32::from_le_bytes(boot.get(60..64).ok_or("missing PE header")?.try_into()?) as usize;
    if boot.get(pe..pe + 6) != Some(b"PE\0\0\x64\xaa")
        || boot.get(pe + 24 + 144..pe + 24 + 152) != Some(&[0; 8])
    {
        return Err("expected an unsigned arm64 boot image".into());
    }
    host::stamp::release_hash(boot)?;
    shipping::base_only(boot, &text)?;
    let mut entries = BTreeMap::new();
    for (name, range) in release::entries(boot, "etc/") {
        if entries.insert(name, &boot[range]).is_some() {
            return Err("duplicate boot metadata".into());
        }
    }
    let expect = |path: &str, bytes: &[u8]| -> Result {
        if entries.get(path).copied() != Some(bytes) {
            return Err(format!("boot image differs from the checkout at {path}").into());
        }
        Ok(())
    };
    expect(host::board::FILE, text.as_bytes())?;
    expect("etc/node/anchors", &host::stamp::placeholder())?;
    expect(
        plugin::kernel::PATH.trim_start_matches('/'),
        plugin::kernel::encode(&kernel::asked(image, &board)?).as_bytes(),
    )?;
    let place = release::stamp_place(boot).ok_or("missing stamp place")?;
    if place.len() != release::STAMP_PLACE_SIZE
        || !release::unstamped(&boot[place])
        || entries.contains_key(plugin::inventory::ADDITIONS)
        || entries.contains_key("etc/note")
        || release::file(boot, "init").is_none_or(|range| range.is_empty())
    {
        return Err("the image is not a generic production build".into());
    }
    let declarations = image::program_files(image, &board)?;
    let count = |prefix: &str| {
        entries
            .keys()
            .filter(|path| path.starts_with(prefix))
            .count()
    };
    if count("etc/plugins/") != declarations.len()
        || count("etc/extensions/") != board.extensions.len()
    {
        return Err("the declarations or pins differ from the board".into());
    }
    let mut inventory = plugin::inventory::Manifest::default();
    for (name, path) in declarations {
        let bytes = fs::read(path)?;
        expect(&format!("etc/plugins/{name}.yaml"), &bytes)?;
        inventory.record(&name, &bytes)?;
    }
    expect(plugin::inventory::BASE, inventory.encode().as_bytes())?;

    let pins = release::pins(boot)?;
    if pins.len() != inputs.extensions.len() || pins.len() != board.extensions.len() {
        return Err("wrong number of extensions".into());
    }
    for ((pin, (name, bytes)), expected) in
        pins.iter().zip(&inputs.extensions).zip(&board.extensions)
    {
        if pin.name != *name || name != expected {
            return Err("extension differs from the board or boot image".into());
        }
        partition(pin, bytes)?;
    }
    paths(&inputs.files, &board.extensions)
}

fn partition(pin: &release::Pin, bytes: &[u8]) -> Result {
    let size = usize::try_from(pin.size)?;
    let end = size
        .checked_next_multiple_of(4096)
        .ok_or("invalid extension size")?;
    let (image, tree) = bytes.split_at_checked(end).ok_or("truncated extension")?;
    let computed = controllers::verity::tree(image, attest::sha256)?;
    if computed.root != pin.hash || computed.bytes != tree || image[size..].iter().any(|b| *b != 0)
    {
        return Err(format!("{} differs from its pin or integrity tree", pin.name).into());
    }
    Ok(())
}

fn paths(files: &[release::File], names: &[String]) -> Result {
    let mut seen = BTreeSet::new();
    let mut missing: BTreeSet<_> = names.iter().map(String::as_str).collect();
    for file in files {
        let (name, path) = file
            .path
            .strip_prefix("/extensions/")
            .and_then(|p| p.split_once('/'))
            .ok_or("not an extension path")?;
        if !names.iter().any(|n| n == name)
            || !seen.insert(&file.path)
            || path.contains(|c: char| c.is_control() || c.is_whitespace())
            || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(format!("invalid or repeated extension path {:?}", file.path).into());
        }
        missing.remove(name);
    }
    if !missing.is_empty() {
        return Err("missing extension file list".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> release::File {
        release::File {
            path: path.into(),
            hash: [5; 32],
        }
    }

    #[test]
    fn only_shipping_boards_can_be_prepared() {
        assert!(matches!(production("qemu".into()), Ok(Image::Boot)));
        assert!(matches!(
            production("spark".into()),
            Ok(Image::Board("spark"))
        ));
        for name in [
            "",
            "../boards/spark",
            "run",
            "/tmp/spark",
            "spark --benchmark",
        ] {
            assert!(production(name.into()).is_err());
        }
    }

    #[test]
    fn the_reviewed_digest_covers_the_identity_and_every_input() {
        let inputs = Inputs {
            boot: vec![1, 2],
            extensions: vec![("driver".into(), vec![3, 4])],
            files: vec![file("/extensions/driver/bin/helper")],
        };
        let header = "unsigned release v1\nboard\nversion\n1\ntime\n";
        let mut bytes = pack(header, &inputs);
        let names = ["driver".to_owned()];
        let digest = release::hex(&attest::sha256(&bytes));
        let held = unpack(&bytes, &digest, header, &names).unwrap();
        assert_eq!(held.boot, inputs.boot);
        assert_eq!(held.extensions, inputs.extensions);
        assert_eq!(held.files, inputs.files);
        for key in ["board", "version", "1\n", "time"] {
            assert!(unpack(&bytes, &digest, &header.replace(key, "other"), &names).is_err());
        }
        for at in [0, header.len() + 8, header.len() + 18, bytes.len() - 2] {
            bytes[at] ^= 1;
            assert!(unpack(&bytes, &digest, header, &names).is_err());
            bytes[at] ^= 1;
        }
        bytes[header.len()..header.len() + 8].fill(0xff);
        let digest = release::hex(&attest::sha256(&bytes));
        assert!(unpack(&bytes, &digest, header, &names).is_err());
    }

    #[test]
    fn an_extension_cannot_claim_a_base_file_or_another_extension() {
        let names = ["driver".to_owned()];
        let valid = file("/extensions/driver/bin/helper");
        paths(std::slice::from_ref(&valid), &names).unwrap();
        assert!(paths(&[], &names).is_err());
        assert!(paths(&[valid.clone(), valid], &names).is_err());
        for path in [
            "/init",
            "/bin/other",
            "/extensions/other/helper",
            "/extensions/driver/../other",
            "/extensions/driver//other",
            "/extensions/driver/./other",
            "/extensions/driver/other\n",
        ] {
            assert!(paths(&[file(path)], &names).is_err(), "{path}");
        }
    }

    #[test]
    fn both_the_extension_and_its_tree_must_match_the_boot_pin() {
        let mut bytes = vec![0; 8192];
        let tree = controllers::verity::tree(&bytes, attest::sha256).unwrap();
        let pin = release::Pin {
            name: "driver".into(),
            size: 8192,
            offset: 0,
            hash: tree.root,
        };
        bytes.extend(tree.bytes);
        partition(&pin, &bytes).unwrap();
        for at in [0, 8192, bytes.len() - 1] {
            bytes[at] ^= 1;
            assert!(partition(&pin, &bytes).is_err());
            bytes[at] ^= 1;
        }
        assert!(partition(&pin, &bytes[..8191]).is_err());
    }
}
