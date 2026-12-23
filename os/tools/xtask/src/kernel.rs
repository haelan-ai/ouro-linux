// SPDX-License-Identifier: MPL-2.0

//! Build a kernel from the board requirements and check its configuration
//! before producing a boot image.

use crate::image::{Image, commit_time, program_files, source_epoch, took};
use crate::scenarios::fixture;
use crate::{
    Result, bench, ceremony, exec, extensions, root, secureboot, shipping, stamp, version, work,
};
use host::board::Board;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;
use std::{env, fs};

/// The target of UEFI programs: the stub (`src/boot/stub`).
const UEFI: &str = "aarch64-unknown-uefi";

/// Builds the kernel for `image` in a container, with `initramfs` and the
/// command line built in, checks the resolved config against the fragment,
/// and puts it, with the board's device tree if it has one, in the UEFI
/// stub, as one UEFI program. The program is generic: it becomes a
/// release, `target/releases/<image>/generic.tar`, which is stamped and
/// signed for Secure Boot, `stamped.tar` beside it (see `signed`).
/// Returns the build's own output, the generic program,
/// target/kernel/<image>/generic.efi, which the build keeps to know
/// it's up to date, with what else it makes beside it, such as a board's
/// device tree.
///
/// The build's inputs are the files in src/machine/kernel/, the initramfs and the
/// command line, so when their fingerprint matches the last build's, Docker
/// is not run at all. When only the initramfs changed, Docker's object
/// cache means the kernel is only linked again.
pub(super) fn kernel(image: Image, initramfs: &Path) -> Result<PathBuf> {
    let (board_file, board, naming) = specification(image, &commit_time()?)?;
    let inputs = root().join("src/machine/kernel");
    let out = work().join("kernel").join(image.name());
    let generic = out.join("generic.efi");
    let stamp = out.join("inputs");

    let fingerprint = format!(
        "{}{:016x}",
        fingerprint(&inputs)?,
        fnv(&[
            fingerprint(&root().join("src/boot/stub"))?.into_bytes(),
            fs::read(initramfs)?,
            image.cmdline(&board).as_bytes().to_vec(),
            naming.join("\n").into_bytes(),
            board.kconfig.join(" ").into_bytes(),
            // Who signs the release: a project's release key, when one is
            // named, and nothing of a ceremony, since a project's release is
            // never stamped here; else the ceremony's db and anchors, which
            // sign and stamp it. Only then is a ceremony made.
            match ceremony::project()? {
                Some(project) => project.read("release")?.into_bytes(),
                None => [
                    secureboot::certificate()?,
                    stamp::anchors()?.encode().into_bytes(),
                ]
                .concat(),
            },
        ]
        .concat())
    );
    let built = fs::read_to_string(&stamp).ok();
    let project = ceremony::project()?.is_some();
    let released = [false, true].map(|stamped| image.release(stamped).exists());
    let wanted = [true, !project];
    if generic.exists() && built.as_deref() == Some(fingerprint.as_str()) && released == wanted {
        if matches!(image, Image::Boot | Image::Board(_) | Image::Benchmark(_)) {
            shipping::base_only(&fs::read(&generic)?, &board_file)?;
        }
        eprintln!("xtask: the {} kernel is up to date", image.name());
        return Ok(generic);
    }

    let Inputs {
        boot: built,
        extensions,
        files,
    } = compile(image, initramfs, &board, &naming)?;
    let step = Instant::now();
    let version = version()?;
    if matches!(image, Image::Boot | Image::Board(_) | Image::Benchmark(_)) {
        shipping::base_only(&built, &board_file)?;
    }
    let release = stamp::release(built, image.name(), &version, extensions, files)?;
    host::stamp::write_release(&image.release(false), &release)?;
    if project {
        let _ = fs::remove_file(image.release(true));
    } else if image.carries_fixture() {
        stamp::with_stranger(
            &image.release(false),
            &image.release(true),
            fixture(image.variant("fixture"))?,
            None,
        )?;
    } else {
        bench::stamp(&image.release(false), &image.release(true), &[])?;
    }
    took(image.name(), "its release, signed and written", step);
    // A machine's release, named so a copy on its own says what it is: by
    // its board, as src/machine/boards/ names it (qemu for boot's).
    if matches!(image, Image::Boot | Image::Board(_) | Image::Benchmark(_)) {
        let named =
            work()
                .join("releases")
                .join(host::stamp::file_name(image.board(), &version, None));
        host::stamp::write_release(&named, &release)?;
    }
    // What earlier builds left beside it, when a release was loose files.
    for file in [
        "BOOTAA64.EFI",
        "stamped.efi",
        "release.manifest",
        "release.sig",
        "stamp.record",
        "stamp.sig",
    ] {
        let _ = fs::remove_file(out.join(file));
    }

    fs::write(stamp, fingerprint)?;
    Ok(generic)
}

/// The only inputs handed to the project for signing.
pub(super) struct Inputs {
    pub boot: Vec<u8>,
    pub extensions: Vec<(String, Vec<u8>)>,
    pub files: Vec<release::File>,
}

/// A staged source copy can lack git. It needs the original timestamp,
/// but neither a signing identity nor a previously signed build.
pub(super) fn prepare(image: Image, time: &str) -> Result<Inputs> {
    let (_, board, naming) = specification(image, time)?;
    let initramfs = crate::image::initramfs(image)?;
    compile(image, &initramfs, &board, &naming)
}

fn specification(image: Image, time: &str) -> Result<(String, Board, [String; 4])> {
    let (board_file, board) = crate::image::board(image.board())?;
    // A driver set is built by its script beside the kernel's build.
    if let Some(modules) = board.modules.as_deref()
        && !root()
            .join("src/machine/kernel")
            .join(format!("{modules}.sh"))
            .is_file()
    {
        return Err(format!(
            "src/machine/boards/{}: the kernel build has no modules {modules} (src/machine/kernel/{modules}.sh)",
            image.board()
        )
        .into());
    }
    // How the kernel names itself: the distribution after its version, the
    // board and the distribution as who built it, and the commit's time.
    let distribution = env!("DISTRIBUTION").to_lowercase().replace(' ', "-");
    let naming = [
        format!("NAME_AFTER_VERSION=-{distribution}"),
        format!("BUILD_USER={}", image.board()),
        format!("BUILD_HOST={distribution}"),
        format!("BUILD_TIMESTAMP={time}"),
    ];
    Ok((board_file, board, naming))
}

/// The same kernel, configuration checks, UEFI stub and extensions for
/// both paths. No project, ceremony or signing material is used here.
fn compile(image: Image, initramfs: &Path, board: &Board, naming: &[String]) -> Result<Inputs> {
    let inputs = root().join("src/machine/kernel");
    let out = work().join("kernel").join(image.name());
    let efi = out.join("BOOTAA64.EFI");
    let linux = out.join("linux.efi");
    let generic = out.join("generic.efi");
    let file = initramfs.file_name().expect("a file").to_string_lossy();
    let dir = initramfs.parent().expect("in a directory");
    let step = Instant::now();
    exec(
        Command::new("docker")
            .args(["buildx", "build", "--platform", "linux/arm64"])
            .args(["--build-arg", "CARGO_BUILD_JOBS"])
            .arg("--build-context")
            .arg(format!("initramfs={}", dir.display()))
            .args(["--build-arg", &format!("INITRAMFS={file}")])
            .args(["--build-arg", &format!("CMDLINE={}", image.cmdline(board))])
            .args([
                "--build-arg",
                &format!(
                    "DEVICETREE={}",
                    board.devicetree.as_deref().unwrap_or_default()
                ),
            ])
            .args([
                "--build-arg",
                &format!("MODULES={}", board.modules.as_deref().unwrap_or_default()),
            ])
            .args([
                "--build-arg",
                &format!("KCONFIG={}", board.kconfig.join(" ")),
            ])
            .args(naming.iter().flat_map(|arg| ["--build-arg", arg]))
            .arg("--output")
            .arg(format!("type=local,dest={}", out.display()))
            .arg(&inputs),
    )?;
    took(image.name(), "the kernel, in Docker", step);
    check_config(&inputs.join("config"), &board.kconfig, &out.join("config"))?;
    check_defaults(
        &inputs.join("config"),
        &board.kconfig,
        &out.join("config"),
        &out.join("defaults"),
    )?;
    check_asked(
        &asked(image, board)?,
        &out.join("config"),
        &image.cmdline(board),
    )?;
    // The firmware starts the UEFI stub, which carries the kernel and the
    // board's device tree, so one signature covers both.
    fs::rename(&efi, &linux)?;
    let tree = board
        .devicetree
        .is_some()
        .then(|| out.join("devicetree.dtb"));
    // A checkout supplies the commit time. A staged build inherits it
    // from the checkout that prepared the source copy.
    let epoch = source_epoch()
        .or_else(|| env::var("SOURCE_DATE_EPOCH").ok())
        .ok_or("missing source timestamp for the UEFI image")?;
    stub(&linux, tree.as_deref(), &generic, &epoch)?;
    let step = Instant::now();
    let extensions = image
        .extensions(board)
        .into_iter()
        .map(|name| {
            let bytes = extensions::partition(&name, image.variant(&name))?;
            if let Image::Benchmark(expected) = image
                && name == "cuda"
            {
                extensions::verify_reference(&bytes, expected)?;
            }
            Ok((name, bytes))
        })
        .collect::<Result<Vec<_>>>()?;
    // Each extension's files, by their paths on the node, for the manifest.
    let mut files = Vec::new();
    for extension in image.extensions(board) {
        for (path, hash) in extensions::files(&extension, image.variant(&extension))? {
            files.push(
                release::File::new(&path, &hash)
                    .ok_or_else(|| format!("{extension}'s file {path} can't be named"))?,
            );
        }
    }
    took(image.name(), "its extensions", step);
    Ok(Inputs {
        boot: fs::read(generic)?,
        extensions,
        files,
    })
}

/// The signed boot image of `image`'s stamped release, as `kernel` left
/// it.
pub(super) fn signed(image: Image) -> Result<Vec<u8>> {
    Ok(host::stamp::read_release(&image.release(true))?.boot)
}

/// 64-bit FNV-1a of `bytes`.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The firmware variables of `disk`'s machine: a file beside the disk, as
/// a machine keeps them in its flash, made with our Secure Boot keys
/// enrolled. A new test disk is a new machine, so `test_disk` removes it.
///
/// Variables older than the keys weren't made with them, so they're made
/// again: the firmware would otherwise boot with Secure Boot off.
pub(super) fn variables(disk: &Path) -> Result<PathBuf> {
    let path = disk.with_extension("vars");
    let keys = secureboot::made()?;
    let made = fs::metadata(&path).and_then(|vars| vars.modified()).ok();
    if made.is_none_or(|made| made < keys) {
        let _ = fs::remove_file(&path);
        secureboot::enroll(&path)?;
    }
    Ok(path)
}

/// A fingerprint of the files in `dir` and its folders, names and contents,
/// as 64-bit FNV-1a. It only has to notice changes, and unlike std's hasher
/// it is the same on every Rust version.
fn fingerprint(dir: &Path) -> Result<String> {
    let mut files = Vec::new();
    let mut folders = vec![dir.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            if path.is_dir() {
                folders.push(path);
            } else if path.is_file() {
                files.push(path);
            }
        }
    }
    files.sort();

    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for path in files {
        let name = path
            .strip_prefix(dir)
            .unwrap_or(&path)
            .as_os_str()
            .as_encoded_bytes()
            .to_vec();
        for chunk in [name, vec![0], fs::read(&path)?, vec![0]] {
            for byte in chunk {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }

    Ok(format!("{hash:016x}\n"))
}

/// Fails if any `CONFIG_*=y` line in the fragment did not survive into the
/// resolved config, which happens when an option's dependencies are not met.
fn check_config(fragment: &Path, board: &[String], resolved: &Path) -> Result {
    let fragment = fs::read_to_string(fragment)?;
    let resolved = fs::read_to_string(resolved)?;
    let set = |name: &str| {
        board
            .iter()
            .any(|option| option.split_once('=').map(|o| o.0) == Some(name))
    };
    // config's options, but those the board sets itself.
    let mut missing: Vec<&str> = fragment
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("CONFIG_") && line.ends_with("=y"))
        .map(|line| line.trim_end_matches("=y"))
        .filter(|name| !set(name))
        .filter(|name| !resolved.lines().any(|have| have == format!("{name}=y")))
        .collect();
    // And the board's own, as it set them.
    for option in board {
        let (name, setting) = option.split_once('=').unwrap_or((option, ""));
        let held = match setting {
            "n" => {
                !resolved
                    .lines()
                    .any(|have| have.starts_with(&format!("{name}=")))
                    || resolved
                        .lines()
                        .any(|have| have == format!("# {name} is not set"))
            }
            _ => resolved
                .lines()
                .any(|have| have == option.as_str() || have == format!("{name}=\"{setting}\"")),
        };
        if !held {
            missing.push(name);
        }
    }

    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!("kernel config is missing: {}", missing.join(", ")).into())
    }
}

/// Fails if the build turned off an option whose default is on without the
/// fragment (or the board) naming it. The build starts from allnoconfig,
/// which turns off everything it can, defaults included, so without this a
/// default such as a CPU erratum's workaround is dropped silently.
/// `defaults` is the same fragment resolved on alldefconfig: an option on
/// there and off here is a dropped default, and the fragment must either
/// set it or list it as `# CONFIG_<NAME> is not set`, with its reason.
fn check_defaults(fragment: &Path, board: &[String], resolved: &Path, defaults: &Path) -> Result {
    let fragment = fs::read_to_string(fragment)?;
    let resolved = fs::read_to_string(resolved)?;
    let defaults = fs::read_to_string(defaults)?;
    let named = |name: &str| {
        fragment.lines().map(str::trim).any(|line| {
            line.strip_prefix(name)
                .is_some_and(|rest| rest.starts_with('='))
                || line == format!("# {name} is not set")
        }) || board
            .iter()
            .any(|option| option.split_once('=').map(|o| o.0) == Some(name))
    };
    let on: std::collections::BTreeSet<&str> = defaults
        .lines()
        .filter_map(|line| line.strip_suffix("=y").or_else(|| line.strip_suffix("=m")))
        .filter(|name| name.starts_with("CONFIG_"))
        .collect();
    let dropped: Vec<&str> = resolved
        .lines()
        .filter_map(|line| line.strip_prefix("# ")?.strip_suffix(" is not set"))
        .filter(|name| on.contains(name) && !named(name))
        .collect();

    if dropped.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "kernel config turns off defaults it doesn't name (set them in src/machine/kernel/config, \
             or list them there as `# CONFIG_<NAME> is not set` with why): {}",
            dropped.join(", ")
        )
        .into())
    }
}

/// What `image`'s kernel is asked for, and by whom: KSPP's recommended
/// settings (`src/machine/kernel/kspp`), init (`src/boot/init/kernel`), each program the image
/// declares (its declaration's `kernel=` lines, a further role's included,
/// by its declared name) and its board (`kconfig=`, as `src/machine/boards/<name>`),
/// each requirement once with every source that asks it. A requirement is
/// away when `src/machine/kernel/config` names it under "Away from what's asked": a
/// config option there with another value, or a command-line option there.
/// What init asks of the kernel, `path` (`src/boot/init/kernel`): one
/// YAML document, its `kernel` list as a declaration's is.
pub(super) fn init_kernel(path: &Path) -> Result<Vec<plugin::kernel::Requirement>> {
    let text = fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let refused =
        |why: String| -> Box<dyn std::error::Error> { format!("{}: {why}", path.display()).into() };
    let mut documents =
        config::yaml::parse(&text).map_err(|why| refused(format!("it is not YAML: {why}")))?;
    let fields = match documents.pop() {
        Some((_, config::yaml::Value::Map(fields))) if documents.is_empty() => fields,
        _ => return Err(refused("it is not YAML: it is one map".to_owned())),
    };
    let mut asked = Vec::new();
    for (key, value) in fields {
        match (key.as_str(), value) {
            ("kernel", config::yaml::Value::List(items)) => {
                for item in items {
                    let line = item.as_str().ok_or_else(|| {
                        refused("kernel lists something that isn't text".to_owned())
                    })?;
                    asked.push(plugin::kernel::Requirement::parse(line).map_err(refused)?);
                }
            }
            (key, _) => return Err(refused(format!("{key} isn't a key it has"))),
        }
    }
    Ok(asked)
}

pub(super) fn asked(image: Image, board: &Board) -> Result<Vec<plugin::kernel::Asked>> {
    use plugin::kernel::{Asked, Requirement};
    // A file of requirements, as src/machine/kernel/kspp: a config line or `cmdline`
    // each, `# ` comments aside.
    let lines = |path: PathBuf| -> Result<Vec<Requirement>> {
        fs::read_to_string(&path)
            .map_err(|err| format!("{}: {err}", path.display()))?
            .lines()
            .map(str::trim)
            .filter(|line| {
                !line.is_empty() && (!line.starts_with('#') || line.ends_with(" is not set"))
            })
            .map(|line| {
                Requirement::parse(line).map_err(|why| format!("{}: {why}", path.display()).into())
            })
            .collect()
    };
    let mut sources = vec![
        (
            "kspp".to_owned(),
            lines(root().join("src/machine/kernel/kspp"))?,
        ),
        (
            "init".to_owned(),
            init_kernel(&root().join("src/boot/init/kernel"))?,
        ),
    ];
    for (name, path) in program_files(image, board)? {
        let text = fs::read_to_string(&path)
            .map_err(|err| format!("{name}'s declaration in {}: {err}", path.display()))?;
        let declared = plugin::Declaration::parse(&name, &text)
            .map_err(|why| format!("{name}'s declaration doesn't hold: {why}"))?;
        sources.push((name, declared.kernel));
    }
    sources.push((
        format!("src/machine/boards/{}", image.board()),
        board
            .kconfig
            .iter()
            .map(|line| Requirement::parse(line).map_err(Into::into))
            .collect::<Result<_>>()?,
    ));

    let away = Away::read(&fs::read_to_string(
        root().join("src/machine/kernel/config"),
    )?);
    let mut asked: Vec<Asked> = Vec::new();
    for (source, requirements) in sources {
        for requirement in requirements {
            match asked
                .iter_mut()
                .find(|asked| asked.requirement == requirement)
            {
                Some(asked) if !asked.sources.contains(&source) => {
                    asked.sources.push(source.clone())
                }
                Some(_) => {}
                None => asked.push(Asked {
                    away: away.names(&requirement),
                    requirement,
                    sources: vec![source.clone()],
                }),
            }
        }
    }
    Ok(asked)
}

/// What `src/machine/kernel/config` names under its last section, headed `# Away from
/// what's asked.`, which runs to the end of the file: each config option
/// set there, and each command-line option on a line `# not on the command
/// line: <option>`, with the comment above it, which says which source it
/// departs from and why.
#[derive(Default)]
pub(super) struct Away {
    /// Each option's line there, with its comment.
    pub(super) options: Vec<(plugin::kernel::Requirement, String)>,
    /// Each command-line option, with its comment.
    pub(super) parameters: Vec<(String, String)>,
}

/// The header of `src/machine/kernel/config`'s section of departures from what's asked.
const AWAY: &str = "# Away from what's asked.";

impl Away {
    pub(super) fn read(config: &str) -> Self {
        let mut away = Self::default();
        let Some((_, section)) = config.split_once(&format!("\n{AWAY}\n")) else {
            return away;
        };
        let mut comment = String::new();
        // Whether the line before named something, so a comment after it
        // starts a new one.
        let mut named = false;
        for line in section.lines().map(str::trim) {
            if line.is_empty() {
                comment.clear();
                named = false;
            } else if let Some(option) = line.strip_prefix("# not on the command line: ") {
                away.parameters
                    .push((option.trim().to_owned(), comment.clone()));
                named = true;
            } else if line.starts_with("CONFIG_") || line.ends_with(" is not set") {
                if let Ok(requirement) = plugin::kernel::Requirement::parse(line) {
                    away.options.push((requirement, comment.clone()));
                }
                named = true;
            } else if let Some(text) = line.strip_prefix('#') {
                if named {
                    comment.clear();
                    named = false;
                }
                comment.push_str(text);
                comment.push('\n');
            }
        }
        away
    }

    /// Whether it names `requirement` as a departure: its option with
    /// another value, or one of its command-line options.
    pub(super) fn names(&self, requirement: &plugin::kernel::Requirement) -> bool {
        use plugin::kernel::Requirement;
        match requirement {
            Requirement::Option { name, .. } => self.options.iter().any(|(set, _)| {
                matches!(set, Requirement::Option { name: n, .. } if n == name)
                    && set != requirement
            }),
            Requirement::Parameter { options, .. } => options
                .iter()
                .any(|option| self.parameters.iter().any(|(named, _)| named == option)),
        }
    }

    /// Whether it names the gap between `requirement` and what was built,
    /// with a comment that names every one of `sources`: its config option,
    /// or each of its command-line options `cmdline` lacks.
    pub(super) fn excuses(
        &self,
        requirement: &plugin::kernel::Requirement,
        sources: &[String],
        cmdline: &[&str],
    ) -> bool {
        use plugin::kernel::Requirement;
        let says = |comment: &str| {
            let comment = comment.to_lowercase();
            !comment.trim().is_empty()
                && sources
                    .iter()
                    .all(|source| comment.contains(&source.to_lowercase()))
        };
        match requirement {
            Requirement::Option { name, .. } => self.options.iter().any(|(set, comment)| {
                matches!(set, Requirement::Option { name: n, .. } if n == name) && says(comment)
            }),
            Requirement::Parameter { options, .. } => options
                .iter()
                .filter(|option| !cmdline.contains(&option.as_str()))
                .all(|option| {
                    self.parameters
                        .iter()
                        .any(|(named, comment)| named == option && says(comment))
                }),
        }
    }
}

/// Fails unless the resolved config and the command line give everything
/// `asked`, or `src/machine/kernel/config` names each gap under "Away from what's
/// asked", the option's own line (or `# not on the command line:
/// <option>`) under a comment naming the source it departs from, and why.
fn check_asked(asked: &[plugin::kernel::Asked], resolved: &Path, cmdline: &str) -> Result {
    let config = plugin::kernel::Config::parse(&fs::read_to_string(resolved)?);
    let away = Away::read(&fs::read_to_string(
        root().join("src/machine/kernel/config"),
    )?);
    let cmdline: Vec<&str> = cmdline.split_whitespace().collect();
    let gaps: Vec<String> = asked
        .iter()
        .filter(|asked| asked.requirement.holds(Some(&config), &cmdline) != Some(true))
        .filter(|asked| !away.excuses(&asked.requirement, &asked.sources, &cmdline))
        .map(|asked| {
            format!(
                "{} ({})",
                asked.requirement.line(),
                asked.sources.join(", ")
            )
        })
        .collect();

    if gaps.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the kernel doesn't give what's asked of it, and src/machine/kernel/config doesn't name \
             why under `{AWAY}` (its own line there, or `# not on the command line: \
             <option>`, under a comment naming the source it departs from and why): {}",
            gaps.join(", ")
        )
        .into())
    }
}

/// Builds the UEFI stub (`src/boot/stub`) carrying `kernel`, the kernel's own
/// UEFI program, and `devicetree`, if the board has one, as the program
/// at `into`.
fn stub(kernel: &Path, devicetree: Option<&Path>, into: &Path, epoch: &str) -> Result {
    // Each image has its own output so another build can't replace
    // stub.efi between Cargo finishing and our copy.
    let target = into.with_file_name("stub");
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = Command::new(cargo);
    build
        .current_dir(root())
        .env("SOURCE_DATE_EPOCH", epoch)
        .args(["build", "--package", "stub", "--release", "--target", UEFI])
        .arg("--target-dir")
        .arg(&target);
    // Docker can export different bytes at the same path with the same
    // timestamp. Give Cargo a digest to track for each file.
    for (name, path) in [
        ("STUB_KERNEL", Some(kernel)),
        ("STUB_DEVICETREE", devicetree),
    ] {
        let digest = format!("{name}_SHA256");
        if let Some(path) = path {
            let hash = attest::sha256(&fs::read(path)?);
            build.env(name, path).env(digest, release::hex(&hash));
        } else {
            build.env_remove(name).env_remove(digest);
        }
    }
    exec(&mut build)?;
    fs::copy(target.join(UEFI).join("release/stub.efi"), into)?;
    Ok(())
}

/// Reproducible builds can replace either file without changing its
/// timestamp or size. Check the bytes the firmware would actually load.
#[test]
fn stub_tracks_contents_at_a_fixed_timestamp() -> Result {
    use std::io::Write;

    const EPOCH: &str = "1672531200";
    let dir = env::temp_dir().join(format!("stub-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let linux = dir.join("linux.efi");
    let tree = dir.join("devicetree.dtb");
    let image = dir.join("generic.efi");
    let write = |path: &Path, bytes: &[u8]| {
        let mut file = fs::File::create(path)?;
        file.write_all(bytes)?;
        file.set_modified(std::time::UNIX_EPOCH)
    };
    let device_tree = |byte| {
        let mut dtb = [byte; 128];
        dtb[..4].copy_from_slice(&0xd00d_feedu32.to_be_bytes());
        dtb[4..8].copy_from_slice(&128u32.to_be_bytes());
        dtb
    };
    let (a, b) = ([b'A'; 128], [b'B'; 128]);
    let (x, y) = (device_tree(b'X'), device_tree(b'Y'));
    for (kernel, dtb) in [(&a, Some(&x)), (&b, Some(&x)), (&b, Some(&y)), (&b, None)] {
        write(&linux, kernel)?;
        if let Some(bytes) = dtb {
            write(&tree, bytes)?;
        }
        stub(&linux, dtb.map(|_| tree.as_path()), &image, EPOCH)?;
        let boot = fs::read(&image)?;
        let contains = |bytes: &[u8]| boot.windows(bytes.len()).any(|part| part == bytes);
        assert_eq!(contains(&a), kernel == &a);
        assert_eq!(contains(&b), kernel == &b);
        assert_eq!(contains(&x), dtb == Some(&x));
        assert_eq!(contains(&y), dtb == Some(&y));
    }
    // A clean build in another directory must produce the same image.
    let clean = dir.join("clean/generic.efi");
    stub(&linux, None, &clean, EPOCH)?;
    assert!(fs::read(&image)? == fs::read(&clean)?);
    fs::remove_dir_all(dir)?;
    Ok(())
}
