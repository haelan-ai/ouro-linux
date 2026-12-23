// SPDX-License-Identifier: MPL-2.0

//! Select the programs for a board, build them and assemble the filesystem
//! the kernel opens at startup.

use crate::kernel::{asked, kernel, signed};
use crate::{
    Result, TARGET, bench, ceremony, credentials, exec, extensions, probes, root, stamp, wants,
    work,
};
use host::board::Board;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;
use std::{env, fs};

/// The core, `/bin/state`, which serves the store, beside init itself,
/// as the run's checks name it. Which programs an image carries comes
/// from their declarations (`discovered`), never from a list.
pub(super) const STATE: &str = "/bin/state";

/// The test programs `run` adds: one leaves orphans and ends at once, one is
/// a controller, one is a name server, one a time server, one uses the
/// store, the controller and the servers, and one asks init to shut down and then ignores
/// SIGTERM.
pub(super) const ORPHANS: &str = "/bin/orphans";
const MIRROR: &str = "/bin/mirror";
const NAMESERVER: &str = "/bin/nameserver";
const TIMESERVER: &str = "/bin/timeserver";
pub(super) const CLIENT: &str = "/bin/client";
pub(super) const HOLDOUT: &str = "/bin/holdout";
const RECOVERY: &str = "/bin/recovery";
const UNSEAL: &str = "/bin/unseal";
const FENCE: &str = "/bin/fence";
const REACH: &str = "/bin/reach";
pub(super) const TESTS: [&str; 10] = [
    ORPHANS, MIRROR, NAMESERVER, TIMESERVER, CLIENT, HOLDOUT, RECOVERY, UNSEAL, FENCE, REACH,
];

/// The test program of `run`'s second boot, which checks the config the
/// first saved came back, then shuts the machine down.
const REBOOT: &str = "/bin/reboot";
/// The test program that ends a program init runs when asked
/// (`fixture.Crash.v1`), as a crash would: the test images' alone.
const CRASH: &str = "/bin/crash";

/// The fixture extension as the upgrade image pins it: another line in
/// `/share/check`, which `fixtures/reboot` knows, so another root hash.
const CHANGED_FIXTURE: extensions::Variant = extensions::Variant {
    label: "upgrade",
    args: &["CHECK=fixture: read through dm-verity, as the upgrade brought it"],
};

/// Kernel hardening options common to every image.
/// `slab_nomerge` and `page_alloc.shuffle=1`: KSPP's, keeping slab caches
/// of different kinds apart and the page allocator's free lists shuffled.
/// `hash_pointers=always`: KSPP's too, every pointer the kernel prints
/// hashed, its crash dumps' included.
const HARDENING: &str = "slab_nomerge page_alloc.shuffle=1 hash_pointers=always";

/// How large a board's disk image is, at least: the partitions its board
/// gives (the Jetson's about 2.5 GiB with its 1 GiB `state`), and a small
/// `models` partition of the rest; a board whose partitions take more gets
/// what they take. Copied onto the board's disk, `models` grows to the
/// drive's end on the first boot (the volume plugin's `grow_models`), so
/// the image stays small to copy.
const BOARD_DISK_SIZE: u64 = 3 << 30;

/// The backup GPT follows the partitions. The installer takes whole
/// MiB, so cover that last fraction as well when a board sets the floor.
pub(super) fn disk_size(board: &Board) -> Result<u64> {
    BOARD_DISK_SIZE
        .max(board.layout.least())
        .checked_next_multiple_of(1 << 20)
        .ok_or_else(|| "board disk size overflows".into())
}

/// Use the shipping board's own extension variant. Never fall back to
/// the Dockerfile's default driver for an absent or unknown board.
pub(super) fn cuda_variant(name: &str) -> Result<&'static extensions::Variant> {
    if name.is_empty()
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || !root().join("src/machine/boards").join(name).is_file()
    {
        return Err("name a board with a CUDA extension, such as spark".into());
    }
    let (_, spec) = board(name)?;
    if !spec.extensions.iter().any(|s| s == "cuda") {
        return Err(format!("{name} has no CUDA extension").into());
    }
    Image::Board(Box::leak(name.to_owned().into_boxed_str()))
        .variant("cuda")
        .ok_or_else(|| format!("{name} has no CUDA driver selection").into())
}

/// Builds init and the test programs, and returns the directory holding them.
pub(super) fn programs() -> Result<PathBuf> {
    // The probes the loader loads, which the image carries as files.
    probes::build()?;
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());

    let mut build = Command::new(cargo);
    build.current_dir(root()).arg("build");

    // A program's installed name identifies a binary. One Cargo package
    // can build several binaries, and a library can share a binary's name.
    // Ask for each target explicitly so a stale executable in the output
    // directory cannot stand in for a target Cargo skipped.
    let programs = discovered()?;
    let executables = programs
        .iter()
        .map(|p| name(&p.path))
        .chain(TESTS.into_iter().map(name))
        .chain([name(REBOOT), name(CRASH), "init"])
        .collect::<std::collections::BTreeSet<_>>();
    let mut owners = std::collections::BTreeSet::new();
    for (executable, package) in wants::plan(executables)? {
        owners.insert(package);
        build.args(["--bin", executable]);
    }
    for package in owners {
        // The version distinguishes local packages from namesakes in the registry.
        build.args([
            "--package",
            &format!("{package}@{}", env!("CARGO_PKG_VERSION")),
        ]);
    }

    // The time the source was last committed, which init never lets the
    // clock start before (`SOURCE_DATE_EPOCH`, as reproducible builds name
    // it): the same for the same commit, so images stay the same bytes.
    if let Some(epoch) = source_epoch() {
        build.env("SOURCE_DATE_EPOCH", epoch);
    }
    exec(build.args(["--release", "--target", TARGET]))?;

    Ok(root().join("target").join(TARGET).join("release"))
}

/// The last commit's time, in seconds since 1970, if this is a git
/// checkout.
pub(super) fn source_epoch() -> Option<String> {
    let output = Command::new("git")
        .current_dir(root())
        .args(["log", "-1", "--format=%ct"])
        .output()
        .ok()?;
    let epoch = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && epoch.parse::<u64>().is_ok()).then_some(epoch)
}

/// Which image to pack: `run`'s, with the test programs; `boot`'s, without
/// them; or the image of `run`'s second boot, which checks the config the
/// first saved.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Image {
    Run,
    Boot,
    Reboot,
    /// What `run`'s second boot upgrades to: the second boot's image, with
    /// the fixture extension changed (`CHANGED_FIXTURE`), so the upgrade
    /// brings it to the other extensions partition.
    Upgrade,
    /// An image that can't start: its init is not a program, so the kernel
    /// panics, as a bad upgrade might. `run` upgrades to it to see the node
    /// go back.
    Broken,
    /// `boot`'s programs for a machine other than QEMU, by its board's
    /// file in `src/machine/boards/`, such as the Jetson Orin Nano developer kit's.
    Board(&'static str),
    /// Only an explicit Spark build with a reviewed reference root.
    Benchmark(&'static str),
}

impl Image {
    /// The test programs it adds to every image's programs.
    pub(super) fn tests(self) -> &'static [&'static str] {
        match self {
            Image::Run => &TESTS,
            Image::Boot => &[],
            // mirror too, the owner of the fixture's config kinds,
            // `fixture.Credential.v1` among them, which scenarios apply;
            // and crash, which ends a program when a scenario asks.
            Image::Reboot | Image::Upgrade => &[REBOOT, MIRROR, CRASH],
            Image::Broken => &[],
            Image::Board(_) | Image::Benchmark(_) => &[],
        }
    }

    /// The board it's for, by its file in `src/machine/boards/`.
    pub(super) fn board(self) -> &'static str {
        match self {
            Image::Board(name) => name,
            Image::Benchmark(_) => "spark",
            _ => "qemu",
        }
    }

    /// The extensions it carries, each pinned in its initramfs: its
    /// board's, such as the Jetson's CUDA, and the test images' fixture,
    /// which `run`'s disk holds in `extensions-a`; `boot`'s none, so it
    /// starts no test program.
    pub(super) fn extensions(self, board: &Board) -> Vec<String> {
        board.extensions.clone()
    }

    /// Whether its stamped release carries the fixture extension: packed
    /// by the cli and stamped in, as any third party's extension is
    /// (`fixture`), never pinned by the build.
    pub(super) fn carries_fixture(self) -> bool {
        matches!(self, Image::Run | Image::Reboot | Image::Upgrade)
    }

    /// How it builds the extension `name`, if not as the extension itself:
    /// the upgrade's changed fixture, or, for a board whose images carry a
    /// driver set, the extension built for that set (`DRIVER`, as the CUDA
    /// extension's libcuda must match the kernel's driver), in a folder of
    /// its own, named for the set.
    pub(super) fn variant(self, name: &str) -> Option<&'static extensions::Variant> {
        if self == Image::Upgrade && name == "fixture" {
            return Some(&CHANGED_FIXTURE);
        }
        if matches!(self, Image::Benchmark(_)) && name == "cuda" {
            return Some(&extensions::REFERENCE);
        }
        let Image::Board(board) = self else {
            return None;
        };
        let modules = self::board(board).ok()?.1.modules?;
        // Named for the rest of the run, as the built-in variants are.
        let label: &'static str = Box::leak(modules.into_boxed_str());
        let arg: &'static str = Box::leak(format!("DRIVER={label}").into_boxed_str());
        Some(Box::leak(Box::new(extensions::Variant {
            label,
            args: Box::leak(Box::new([arg])),
        })))
    }

    /// Its releases, generic and stamped, each one file: an OCI image
    /// (`release::layout`) with its boot image, the extensions it pins and
    /// its manifest, signed with the release key.
    pub(super) fn release(self, stamped: bool) -> PathBuf {
        let file = if stamped {
            "stamped.tar"
        } else {
            "generic.tar"
        };
        work().join("releases").join(self.name()).join(file)
    }

    /// Its name, for its kernel's directory.
    pub(super) fn name(self) -> &'static str {
        match self {
            Image::Run => "run",
            Image::Boot => "boot",
            Image::Reboot => "reboot",
            Image::Upgrade => "upgrade",
            Image::Broken => "broken",
            Image::Board(name) => name,
            Image::Benchmark(_) => "spark",
        }
    }

    /// The board's kernel options come first. Init reads the OS options
    /// under the build's prefix. Every image arms the watchdog for 30 s.
    /// Test images also ask for plain output on the board's console.
    pub(super) fn cmdline(self, board: &Board) -> String {
        let prefix = plugin::kernel::PREFIX;
        let mut line = format!(
            "{} panic=-1 {prefix}node.watchdog=30 {HARDENING}",
            board.cmdline
        );
        if !matches!(self, Image::Boot | Image::Board(_) | Image::Benchmark(_)) {
            line.push_str(&format!(" {prefix}node.console=plain"));
        }
        line
    }

    /// Its file under `target`. Each image gets its own, so one can run
    /// while another builds, and so does its disk, which QEMU locks.
    pub(super) fn file(self) -> String {
        match self {
            Image::Run => "initramfs.cpio".to_owned(),
            Image::Board(name) => format!("initramfs-{name}.cpio"),
            _ => format!("initramfs-{}.cpio", self.name()),
        }
    }
}

/// The tag of linux-firmware that boards' `firmware=` lines are fetched
/// at, so a board's firmware is the same bytes every build.
const LINUX_FIRMWARE: &str = "20251111";

/// The file at `path` in linux-firmware, at `LINUX_FIRMWARE`, fetched once
/// into `target/firmware` and checked against `sha256`.
fn linux_firmware(path: &str, sha256: &str) -> Result<PathBuf> {
    let file = root()
        .join("target/firmware")
        .join(LINUX_FIRMWARE)
        .join(path);
    if !file.exists() {
        let url = format!(
            "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/{path}?h={LINUX_FIRMWARE}"
        );
        eprintln!("xtask: fetching {url}");
        fs::create_dir_all(file.parent().expect("in a directory"))?;
        let partial = file.with_extension("partial");
        let status = Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--output",
            ])
            .arg(&partial)
            .arg(&url)
            .status()?;
        if !status.success() {
            return Err(format!("fetching {url} failed").into());
        }
        fs::rename(&partial, &file)?;
    }
    let found: String = stamp::sha256(&fs::read(&file)?)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if found != sha256 {
        fs::remove_file(&file)?;
        return Err(format!(
            "{path} is sha256:{found}, not the pinned sha256:{sha256}; removed it"
        )
        .into());
    }
    Ok(file)
}

/// The board `name`, from `src/machine/boards/<name>`: its file, as an image carries
/// it, and what it says.
pub(super) fn board(name: &str) -> Result<(String, Board)> {
    // A machine's, or a test's own (tests/fixtures/boards), such as the upgrade
    // scenario's: src/machine/boards/ holds only the machines a release is built for.
    let path = [
        root().join("src/machine/boards"),
        root().join("tests/fixtures/boards"),
    ]
    .into_iter()
    .map(|dir| dir.join(name))
    .find(|path| path.exists())
    .unwrap_or_else(|| root().join("src/machine/boards").join(name));
    let text = fs::read_to_string(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    let board = Board::parse(&text).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok((text, board))
}

/// Packs init, the programs and `image`'s test programs into an initramfs
/// and returns its path.
pub(super) fn initramfs(image: Image) -> Result<PathBuf> {
    let (text, board) = self::board(image.board())?;
    let mut archive = Cpio::default();
    archive.dir("dev");
    // The kernel opens /dev/console for init's stdin, stdout and stderr,
    // before init mounts devtmpfs over /dev.
    archive.char_device("dev/console", 0o600, 5, 1);
    // The trust anchors' place, which stamping fills: in every image, the
    // broken one too, since each is stamped and signed.
    archive.dir("etc");
    archive.dir("etc/node");
    archive.file(
        pki::ANCHORS.trim_start_matches('/'),
        0o444,
        &stamp::placeholder(),
    );
    // The test programs sign the config they apply, as the test signer, a
    // key every program on such a node can read: only test images carry
    // it. A node's first config comes from install, signed.
    if !image.tests().is_empty() {
        archive.file(
            "etc/node/signer",
            0o444,
            credentials::signer()?.encode().as_bytes(),
        );
    }
    // Its board's file, which `cli node install` lays the disk out
    // by, and the node can read.
    archive.file(host::board::FILE, 0o444, text.as_bytes());
    // The firmware its drivers load, each with its license beside it,
    // where the kernel's loader looks.
    if !board.firmware.is_empty() {
        archive.dir("lib");
        archive.dir("lib/firmware");
    }
    let mut made = Vec::new();
    for file in &board.firmware {
        for (path, sha256, name) in [
            (&file.path, &file.sha256, file.path.clone()),
            (&file.license, &file.license_sha256, file.license_path()),
        ] {
            // Each folder it's in, once: the kernel unpacks no file into a
            // folder the archive hasn't made.
            let mut dir = String::from("lib/firmware");
            if let Some((folders, _)) = name.rsplit_once('/') {
                for part in folders.split('/') {
                    dir = format!("{dir}/{part}");
                    if !made.contains(&dir) {
                        archive.dir(&dir);
                        made.push(dir.clone());
                    }
                }
            }
            archive.file(
                &format!("lib/firmware/{name}"),
                0o444,
                &fs::read(linux_firmware(path, sha256)?)?,
            );
        }
    }
    // The run's image lists a module that isn't one, as a driver that
    // won't load would be: init's loader says so, the node publishes it
    // failed, and boots on (`modules_over_apid`).
    if image == Image::Run {
        archive.dir("lib");
        archive.dir("lib/modules");
        archive.file("lib/modules/broken.ko", 0o444, b"not a module\n");
        archive.file("lib/modules/order", 0o444, b"/lib/modules/broken.ko\n");
        // A driver set for the run alone, with no devices and one fault
        // line: the kernel's own words when the host grows the test disk,
        // which the kernel plugin makes a fault of (`faults_over_apid`).
        archive.file("lib/modules/devices", 0o444, FAULT_SET.as_bytes());
    }
    if image == Image::Broken {
        archive.file("init", 0o755, b"not a program\n");
        let empty = plugin::inventory::Manifest::default().encode();
        archive.file(plugin::inventory::BASE, 0o444, empty.as_bytes());
        let path = work().join(image.file());
        // This deliberately unbootable image still takes the normal stamp.
        let mut bytes = archive.finish();
        bytes.extend(release::stamp_place_built());
        fs::write(&path, bytes)?;
        return Ok(path);
    }

    let programs = programs()?;
    let read = |path: &str| fs::read(programs.join(name(path)));
    // Mount points.
    archive.dir("proc");
    archive.dir("sys");
    archive.dir("run");
    // The resolver's settings, which the network plugin writes under /run.
    archive.symlink("etc/resolv.conf", "/run/node/etc/resolv.conf");
    archive.symlink("etc/hosts", "/run/node/etc/hosts");
    archive.file("init", 0o755, &read("init")?);
    // Each program's folders, parents first: the kernel unpacks a file
    // only into a folder the archive made before it.
    let (parents, files) = packed(image, &text)?;
    for parent in &parents {
        archive.dir(parent);
    }
    for program in &files {
        archive.file(program.trim_start_matches('/'), 0o755, &read(program)?);
    }
    // Each program's declaration, from its folder: what init starts it as.
    // The plugins an extension carries are declared here, in the signed
    // image, as a stamp declares them; the extension says nothing of what
    // may run.
    archive.dir("etc/plugins");
    let mut inventory = plugin::inventory::Manifest::default();
    // A type has one writer: an image whose declarations name one twice
    // isn't made.
    let mut writers: std::collections::BTreeMap<(String, String), String> = Default::default();
    // And each program its own user: a plugin's user comes from its
    // declaration alone, so two that name one are refused here, whatever
    // folder they come from.
    let mut users: std::collections::BTreeMap<u32, String> = Default::default();
    let board_file = text.as_str();
    for (name, path) in program_files(image, &board)? {
        let text = fs::read_to_string(&path)
            .map_err(|err| format!("{name}'s declaration in {}: {err}", path.display()))?;
        let text = if matches!(image, Image::Benchmark(_)) && name == "gpu" {
            let (_, rest) = text.split_once('\n').ok_or("missing GPU declaration")?;
            format!(
                "description: \"benchmark only, llama.cpp b13681 CUDA for one Nano conversation\"\n{rest}"
            )
        } else {
            text
        };
        let declared = plugin::Declaration::parse(&name, &text)
            .map_err(|why| format!("{name}'s declaration doesn't hold: {why}"))?;
        declared.check_roles()?;
        on_its_board(&declared, board_file)?;
        // Its probes' object, which the loader loads for it, packed where
        // its declaration says, from where `cargo xtask probes` builds it.
        if let Some(path) = &declared.probes {
            let file = std::path::Path::new(path)
                .file_name()
                .ok_or_else(|| format!("{name}'s probes={path} names no file"))?;
            let built = root()
                .join("target/probes/bpfel-unknown-none/release")
                .join(file);
            match fs::read(&built) {
                Ok(bytes) => {
                    let inside = payload_path(path)?;
                    if let Some((folder, _)) = inside.rsplit_once('/') {
                        let mut at = String::new();
                        for part in folder.split('/') {
                            at = if at.is_empty() {
                                part.to_owned()
                            } else {
                                format!("{at}/{part}")
                            };
                            archive.dir(&at);
                        }
                    }
                    archive.file(inside, 0o444, &bytes);
                }
                Err(_) => eprintln!(
                    "xtask: {name}'s probes aren't built ({}): cargo xtask probes; it starts without them",
                    built.display()
                ),
            }
        }
        // A test program may stand in for another's user, as recovery's
        // does for the console's: that's what it tests.
        let test = path.starts_with(root().join("tests/fixtures"));
        if let Some(other) = users.insert(declared.user, name.clone()).filter(|_| !test) {
            return Err(format!(
                "{other} and {name} are both declared as user {}: each program is its own user",
                declared.user
            )
            .into());
        }
        for typed in declared.types {
            if let Some(other) = writers.insert(typed.clone(), name.clone()) {
                return Err(format!(
                    "{}/{} is declared by {other} and {name}: a type has one writer",
                    typed.0, typed.1
                )
                .into());
            }
        }
        inventory.record(&name, text.as_bytes())?;
        archive.file(&format!("etc/plugins/{name}.yaml"), 0o444, text.as_bytes());
    }
    // The project authenticates these declarations in the base release.
    // The stamp supplies a separate, mandatory list for accepted additions.
    archive.file(
        plugin::inventory::BASE,
        0o444,
        inventory.encode().as_bytes(),
    );
    // What its kernel is asked for, and by whom, so the node can check the
    // kernel it runs (the kernel plugin).
    archive.dir("etc/kernel");
    archive.file(
        plugin::kernel::PATH.trim_start_matches('/'),
        0o444,
        plugin::kernel::encode(&asked(image, &board)?).as_bytes(),
    );
    // Each extension's pin, which the volume plugin opens it by, and the
    // directory it's mounted on, since the root is read-only.

    let extensions = image.extensions(&board);
    if !extensions.is_empty() {
        archive.dir("etc/extensions");
        archive.dir("extensions");
    }
    for name in &extensions {
        archive.file(
            &format!("etc/extensions/{name}"),
            0o444,
            &extensions::pin(name, image.variant(name))?,
        );
        archive.dir(&format!("extensions/{name}"));
    }

    // A note the builder gives (`XTASK_NOTE`), so a second release of one
    // image, for the same board, differs from the first by it alone.
    if let Some(note) = env::var_os("XTASK_NOTE") {
        archive.file("etc/note", 0o444, note.to_string_lossy().as_bytes());
    }

    // After the archive's end, the stamp place, which a stamp writes the
    // plugins an organization accepts into (`release::stamp_place`).
    let mut bytes = archive.finish();
    bytes.extend(release::stamp_place_built());
    let path = work().join(image.file());
    fs::write(&path, bytes)?;

    Ok(path)
}

/// Each additional role has its own identity and grants. Use the same
/// scan for the kernel requirements and the programs in the archive.
pub(super) fn program_files(image: Image, board: &Board) -> Result<Vec<(String, PathBuf)>> {
    let mut files = Vec::new();
    for (name, folder) in declared(image, board)? {
        files.push((name.clone(), folder.join(plugin::FILE)));
        let mut roles = Vec::new();
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let file = entry.file_name();
            let file = file
                .to_str()
                .ok_or_else(|| format!("invalid file name in {}", folder.display()))?;
            if let Some(role) = file.strip_suffix(plugin::ROLE) {
                roles.push((format!("{name}-{role}"), entry.path()));
            }
        }
        roles.sort();
        files.extend(roles);
    }
    Ok(files)
}

/// The programs `image` declares, each by its name and the folder its
/// `declaration` is in: what init starts it as. The base image's, by
/// name, those its board carries what they need of (`base`); the
/// products' and the test programs'; then those each extension it
/// carries brings (`carried`).
pub(super) fn declared(image: Image, board: &Board) -> Result<Vec<(String, PathBuf)>> {
    let (text, _) = self::board(image.board())?;
    let mut folders: Vec<(String, PathBuf)> = base(&text)?
        .into_iter()
        .map(|program| (program.name, program.folder))
        .collect();
    for program in fixtures(image.tests())? {
        folders.push((program.name, program.folder));
    }
    folders.extend(carried(&image.extensions(board))?);
    Ok(folders)
}

/// The package identifies the program. Its declaration selects the path
/// inside the image, independently of where the source lives.
pub(super) struct Discovered {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) folder: PathBuf,
    pub(super) declaration: plugin::Declaration,
}

/// Every program declared under `folders`, by name: each `declaration`
/// beside a program's code (a `<role>.declaration` beside it is the same
/// program as another user, packed with it).
pub(super) fn declarations(folders: &[PathBuf]) -> Result<Vec<Discovered>> {
    let mut found = Vec::new();
    for (name, file) in wants::found(folders)? {
        if file.file_name().is_none_or(|file| file != plugin::FILE) {
            continue;
        }
        let declaration = wants::read(&name, &file)?;
        found.push(Discovered {
            path: declaration.path.clone(),
            folder: file.parent().map(Path::to_path_buf).unwrap_or_default(),
            name,
            declaration,
        });
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

/// The node's own programs (`wants::DECLARED`) that no extension carries:
/// what every image may hold, by name, each built for musl.
pub(super) fn discovered() -> Result<Vec<Discovered>> {
    Ok(declarations(&wants::folders())?
        .into_iter()
        .filter(|program| program.declaration.extension.is_none())
        .collect())
}

/// A lab image adds specific executable paths in a specific order. Look
/// them up only among the fixtures. A release never needs this directory.
pub(super) fn fixtures(paths: &[&str]) -> Result<Vec<Discovered>> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let mut available = declarations(&[root().join("tests/fixtures")])?;
    paths
        .iter()
        .map(|path| {
            let index = program_index(&available, path)?;
            Ok(available.swap_remove(index))
        })
        .collect()
}

/// Select by the exact path declared in the image. Guessing a folder
/// from a path can silently select another program with the same name.
pub(super) fn program_index(programs: &[Discovered], path: &str) -> Result<usize> {
    let mut matches = programs
        .iter()
        .enumerate()
        .filter(|(_, program)| program.path == path);
    let (index, first) = matches
        .next()
        .ok_or_else(|| format!("no program declares {path}"))?;
    if let Some((_, other)) = matches.next() {
        return Err(format!(
            "{} and {} both declare {path}",
            first.folder.display(),
            other.folder.display(),
        )
        .into());
    }
    Ok(index)
}

/// The base image's programs on the board whose file is `board`: each
/// discovered program whose board lines it carries, by name.
pub(super) fn base(board: &str) -> Result<Vec<Discovered>> {
    Ok(discovered()?
        .into_iter()
        .filter(|program| program.declaration.unmet_on(board).is_empty())
        .collect())
}

/// The programs `extensions` bring, each by its name and folder: every
/// declaration under the node's own folders and the test programs' whose
/// `extension=` names one of them, in their order, each's by name. A test
/// program ships so only with an extension only test images carry.
fn carried(extensions: &[String]) -> Result<Vec<(String, PathBuf)>> {
    let folders: Vec<PathBuf> = wants::DECLARED
        .iter()
        .copied()
        .chain(["tests/fixtures"])
        .map(|top| root().join(top))
        .collect();
    let found = declarations(&folders)?;
    Ok(extensions
        .iter()
        .flat_map(|extension| {
            found
                .iter()
                .filter(move |program| program.declaration.extension.as_ref() == Some(extension))
                .map(|program| (program.name.clone(), program.folder.clone()))
        })
        .collect())
}

/// The image builder alone writes declarations and their inventories.
/// Programs and probe objects can never supply a file at those paths.
pub(super) fn payload_path(path: &str) -> Result<&str> {
    let inside = path.trim_start_matches('/');
    if inside
        .split('/')
        .any(|part| matches!(part, "" | "." | ".."))
        || inside == "etc"
        || Path::new(inside).starts_with("etc/node")
        || Path::new(inside).starts_with("etc/plugins")
    {
        return Err(format!("invalid or reserved program path {path}").into());
    }
    Ok(inside)
}

/// What `image` packs of its programs on the board whose file is
/// `board`: the folders they're in, by name, so each parent comes before
/// what's in it, as the kernel unpacks them; and each program's path, the
/// base image's by name, then the products' and the test programs'.
pub(super) fn packed(image: Image, board: &str) -> Result<(Vec<String>, Vec<String>)> {
    let files: Vec<String> = base(board)?
        .into_iter()
        .map(|program| program.path)
        .chain(image.tests().iter().map(|path| (*path).to_owned()))
        .collect();
    let mut parents: Vec<String> = Vec::new();
    for path in &files {
        let path = payload_path(path)?;
        for (at, _) in path.match_indices('/') {
            if !parents.iter().any(|parent| parent == &path[..at]) {
                parents.push(path[..at].to_owned());
            }
        }
    }
    parents.sort();
    Ok((parents, files))
}

/// Refuses a program on a board that doesn't carry what it needs of one,
/// in `Declaration::unmet_on`'s words.
pub(super) fn on_its_board(declaration: &plugin::Declaration, board: &str) -> Result {
    let unmet = declaration.unmet_on(board);
    if unmet.is_empty() {
        Ok(())
    } else {
        Err(unmet.join("; ").into())
    }
}

/// The reference is an explicit one-off board build, isolated from delivery.
pub(super) fn board_command(name: &str, args: Vec<String>) -> Result {
    // Images are named for the rest of the run, as the built-in ones are.
    let name: &'static str = Box::leak(name.to_owned().into_boxed_str());
    match args.as_slice() {
        [] => board_image(Image::Board(name)),
        [flag, expected] if name == "spark" && flag == "--benchmark" => {
            if ceremony::project()?.is_none() || work() == root().join("target") {
                return Err("set XTASK_PROJECT and a separate XTASK_WORK for the benchmark".into());
            }
            extensions::check_reference(expected)?;
            board_image(Image::Benchmark(Box::leak(
                expected.clone().into_boxed_str(),
            )))
        }
        _ => Err(format!("{name}: invalid board options").into()),
    }
}

/// Builds `boot`'s programs for the board `src/machine/boards/<name>` describes, and
/// installs its stamped release, `releases/<name>/stamped.tar`, as `cli
/// node install` does, on `<name>-disk.img` in the work directory: laid
/// out for the board, with its device tree, if it has one, inside the
/// signed image, its extensions in `extensions-a`, and the firmware's keys
/// beside it in `<name>-disk.enroll/`. Copied onto the board's disk, its
/// firmware starts the fallback path; the admin's credentials reach it as
/// they reach every node. The signed image alone is `<name>.efi` beside it,
/// for firmware that boots it over the network (UEFI HTTP boot), where it
/// opens no disk and waits to be installed.
/// When the tree's newest commit was made, in UTC, as the kernel writes a
/// build's time (`Thu Dec 18 09:44:12 UTC 2026`), for a name two builds of
/// one tree share.
pub(super) fn commit_time() -> Result<String> {
    let output = Command::new("git")
        .args([
            "log",
            "-1",
            "--format=%cd",
            "--date=format-local:%a %b %e %H:%M:%S UTC %Y",
        ])
        .env("TZ", "UTC")
        .current_dir(root())
        .output()?;
    if !output.status.success() {
        return Err("git can't say when the tree's newest commit was made".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim()
        .replace("  ", " "))
}

/// Says how long a step of a build took, a line each, as it goes.
pub(super) fn took(what: &str, step: &str, since: Instant) {
    eprintln!(
        "xtask: {what}: {step} took {:.0} s",
        since.elapsed().as_secs_f64()
    );
}

fn board_image(image: Image) -> Result {
    let name = image.board();
    let (_, board) = self::board(name)?;
    // The kernel's build stamps its release, its extensions in it.
    let step = Instant::now();
    let initramfs = initramfs(image)?;
    took(name, "its programs and initramfs", step);
    kernel(image, &initramfs)?;
    if ceremony::project()?.is_some() {
        println!(
            concat!(
                "xtask: built release {}, signed with the project's release key; stamping it and installing it are an organization's: ",
                env!("CLI"),
                " release stamp, then ",
                env!("CLI"),
                " node install"
            ),
            image.release(false).display()
        );
        return Ok(());
    }
    let release = image.release(true);
    let efi = work().join(format!("{name}.efi"));
    fs::write(&efi, signed(image)?)?;
    let disk = work().join(format!("{name}-disk.img"));
    ceremony::ready()?;
    credentials::signer()?;
    bench::install(
        &ceremony::dir(),
        &credentials::signer_path(),
        &release,
        &disk,
        disk_size(&board)?,
    )?;
    let installed = host::stamp::read_release(&release)?;
    credentials::admin()?;
    println!(
        "xtask: installed release {} on {}, with {}; copy it onto the board's disk with dd, or boot {} over the network, and connect with the credentials in {}",
        installed.name,
        disk.display(),
        if installed.extensions.is_empty() {
            "no extensions".to_owned()
        } else {
            installed
                .extensions
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        },
        efi.display(),
        credentials::admin_path().display()
    );
    Ok(())
}

/// The run's driver set: no devices, and one fault line, the kernel's own
/// words when the host grows the test disk (`virtio_blk virtio1: [vda] new
/// size: …`), so a fault the kernel itself prints is one the host can cause.
const FAULT_SET: &str = "\
group: gpu
fault:
  - driver: virtio_blk
    line: \"virtio_blk {device}: [{code}] new size: {text}\"
    keep: 4
";

/// A program's file name, which is also its package's name.
pub(super) fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A cpio archive in the "newc" format, which the kernel unpacks as the
/// initramfs. Entries are owned by root with a zero mtime, so the same inputs
/// always produce the same bytes.
#[derive(Default)]
pub(super) struct Cpio {
    bytes: Vec<u8>,
    inode: u32,
}

impl Cpio {
    const DIR: u32 = 0o040000;
    const CHAR_DEVICE: u32 = 0o020000;
    const FILE: u32 = 0o100000;
    const SYMLINK: u32 = 0o120000;

    pub(super) fn dir(&mut self, name: &str) {
        self.entry(name, Self::DIR | 0o755, 2, (0, 0), &[]);
    }

    fn char_device(&mut self, name: &str, perm: u32, major: u32, minor: u32) {
        self.entry(name, Self::CHAR_DEVICE | perm, 1, (major, minor), &[]);
    }

    /// A symbolic link at `name`; its data is the path it points to.
    fn symlink(&mut self, name: &str, target: &str) {
        self.entry(name, Self::SYMLINK | 0o777, 1, (0, 0), target.as_bytes());
    }

    pub(super) fn file(&mut self, name: &str, perm: u32, data: &[u8]) {
        self.entry(name, Self::FILE | perm, 1, (0, 0), data);
    }

    pub(super) fn finish(mut self) -> Vec<u8> {
        self.entry("TRAILER!!!", 0, 1, (0, 0), &[]);
        self.bytes
    }

    fn entry(&mut self, name: &str, mode: u32, links: u32, rdev: (u32, u32), data: &[u8]) {
        self.inode += 1;
        let size = u32::try_from(data.len()).expect("initramfs entries are under 4 GiB");
        let name_size = u32::try_from(name.len() + 1).expect("names are short");

        // ino, mode, uid, gid, nlink, mtime, filesize, devmajor, devminor,
        // rdevmajor, rdevminor, namesize, check
        let fields = [
            self.inode, mode, 0, 0, links, 0, size, 0, 0, rdev.0, rdev.1, name_size, 0,
        ];

        self.bytes.extend_from_slice(b"070701");
        for field in fields {
            write!(self.bytes, "{field:08x}").expect("writing to a Vec cannot fail");
        }
        self.bytes.extend_from_slice(name.as_bytes());
        self.bytes.push(0);
        self.align();
        self.bytes.extend_from_slice(data);
        self.align();
    }

    /// Header plus name, and file data, each end on a 4-byte boundary.
    fn align(&mut self) {
        while !self.bytes.len().is_multiple_of(4) {
            self.bytes.push(0);
        }
    }
}
