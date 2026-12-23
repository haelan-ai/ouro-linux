// SPDX-License-Identifier: MPL-2.0

//! Extensions an organization adds, and `cli extension pack` (see
//! the Claude Doc "Third-party plugins").
//!
//! An extension is a directory: whatever its plugins and programs need,
//! such as `bin/` and `lib/`, and `plugins/`, if it declares any, with a
//! declaration for each, as its author wrote it. One may declare none,
//! such as a pack of libraries. Packing makes it one file
//! (`platform::release::layout::Extension`): the extension as it goes on an
//! extensions partition, EROFS with its dm-verity tree, each declaration,
//! and a manifest naming the extension by its root hash and each file in
//! it by its SHA-256.
//!
//! An organization adds an extension when it stamps its image: the stamp
//! pins it and writes each declaration into the signed image, with the
//! user the stamp gives that plugin and its extension, which an author's
//! declaration doesn't name. Only that signed copy counts on the node.
//!
//! The extension's files are root's, as every extension's are, and their
//! modes are made plain: directories 0755, files 0755 if the author's
//! has any execute bit and 0644 if not. So the plugins' users can read
//! them, and the same directory packs to the same bytes, whatever the
//! author's umask.

use std::{collections::BTreeMap, ffi::OsStr, fs, ops::Range, path::Path};

use erofs::Node;

use crate::ceremony::Ceremony;
use platform::plugin::Declaration;
use platform::release::{EXTENSION_ALIGNMENT, File, Pin, layout};

/// The users the stamp gives plugins, apart from the built-in plugins'
/// (from 1000).
pub const USERS: Range<u32> = 20000..60000;

/// The user the stamp gives the plugin `name`: from its name, so a plugin
/// is the same user in every image an organization stamps it into.
pub fn user(name: &str) -> u32 {
    let hash = platform::attest::sha256(name.as_bytes());
    let at = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]);
    USERS.start + at % (USERS.end - USERS.start)
}

/// `text`, the author's declaration of the plugin `name` in the extension
/// `extension`, as the image holds it once accepted: with the user the
/// stamp gives it, and its extension, which only the stamp gives.
pub fn accepted(name: &str, extension: &str, text: &str) -> Result<Declaration, String> {
    if !plain(name) {
        return Err(format!("{name:?} can't be a program's name"));
    }
    for line in text.lines() {
        if let Some((key @ ("user" | "extension"), _)) = line.split_once(':') {
            return Err(format!(
                "the program {name} names its {key}, which the stamp gives it"
            ));
        }
    }
    let text = format!(
        "{}\nuser: {}\nextension: {extension}\n",
        text.trim_end(),
        user(name)
    );
    let program =
        Declaration::parse(name, &text).map_err(|why| format!("the program {name}: {why}"))?;
    program.check_roles()?;
    Ok(program)
}

/// The extension in `dir`, named as `dir` is, packed, its manifest signed
/// with `project`'s release key as a release's is
/// (`crate::stamp::sign_manifest`), with that key's certificate.
pub fn pack(dir: &Path, project: &Ceremony) -> Result<layout::Extension, String> {
    let name = dir
        .canonicalize()
        .ok()
        .and_then(|dir| dir.file_name().and_then(OsStr::to_str).map(str::to_owned))
        .filter(|name| plain(name))
        .ok_or_else(|| format!("{}'s name can't be an image's", dir.display()))?;
    let tree = plainly(Node::read(dir).map_err(|err| format!("{}: {err}", dir.display()))?);
    let empty = BTreeMap::new();
    let plugins = match tree.find("plugins") {
        Some(Node::Directory(_, plugins)) => plugins,
        None => &empty,
        Some(_) => return Err(format!("{}/plugins isn't a directory", dir.display())),
    };
    let mut declarations = Vec::new();
    let mut parsed = Vec::new();
    for (file, node) in plugins {
        let plugin = platform::plugin::named(file)
            .ok_or_else(|| format!("plugins/{file} isn't a declaration, <name>.yaml"))?;
        let Node::File(_, text) = node else {
            return Err(format!("plugins/{file} isn't a file"));
        };
        let text =
            std::str::from_utf8(text).map_err(|_| format!("plugins/{plugin} isn't UTF-8 text"))?;
        let declaration = accepted(plugin, &name, text)?;
        let inside = &declaration.path[format!("/extensions/{name}/").len()..];
        match tree.find(inside) {
            Some(Node::File(mode, _)) if mode & 0o111 != 0 => {}
            Some(Node::Link(_)) => {}
            _ => {
                return Err(format!(
                    "the program {plugin} runs {}, which isn't a file in {}",
                    declaration.path,
                    dir.display()
                ));
            }
        }
        declarations.push((plugin.to_owned(), text.as_bytes().to_vec()));
        parsed.push(declaration);
    }
    // What its own programs can be held to alone: no name produced twice,
    // no loop of waits. Their wants are met by the release it joins, at
    // the stamp.
    let (programs, _) = platform::plugin::satisfied::programs(&parsed);
    let found: Vec<String> = platform::plugin::satisfied::satisfied(&programs)
        .iter()
        .filter(|one| one.reason != platform::plugin::satisfied::Reason::Unproduced)
        .map(ToString::to_string)
        .collect();
    if !found.is_empty() {
        return Err(format!(
            "the image {name} doesn't hold: {}",
            found.join("; ")
        ));
    }

    let image = erofs::image(&tree)?;
    let hashes = controllers::verity::tree(&image, platform::attest::sha256)?;
    let manifest = platform::release::extension::Manifest {
        extension: platform::release::Extension {
            name: name.clone(),
            hash: hashes.root,
        },
        size: image.len() as u64,
        files: tree
            .files()
            .into_iter()
            .map(|(path, bytes)| File {
                path: format!("/extensions/{name}/{path}"),
                hash: platform::attest::sha256(bytes),
            })
            .collect(),
    };
    let manifest = manifest.encode();
    let signature = crate::sign::ecdsa(&project.private("release")?, manifest.as_bytes())?;
    let mut extension = image;
    extension.extend(hashes.bytes);
    Ok(layout::Extension {
        name,
        extension,
        manifest: manifest.into_bytes(),
        signature,
        certificate: Some(project.read("release")?.into_bytes()),
        declarations,
    })
}

/// The project packs sign with: `project`, opened from the home's project
/// folder `folder`, if it holds a release key; or why there is none.
pub fn packer(project: Option<Ceremony>, folder: &Path) -> Result<Ceremony, String> {
    project
        .filter(|project| project.private("release").is_ok())
        .ok_or_else(|| {
            format!(
                concat!(
                    "packing an image needs its project's release key, in {}: an image is signed with its project's release key; ",
                    env!("CLI"),
                    " project ceremony founds a project, and ",
                    env!("CLI"),
                    " unlock --project opens a sealed one"
                ),
                folder.display()
            )
        })
}

/// Filing accepts a manifest signed by a known project. The contents
/// check shared with stamping covers the extension's root hash and every
/// program declaration. A missing declaration invalidates the image.
pub fn checked(
    extension: &layout::Extension,
    known: &[std::path::PathBuf],
) -> Result<platform::release::extension::Manifest, String> {
    let name = &extension.name;
    if extension.signature.is_empty() {
        return Err(format!(
            "the image {name} carries no signature: it was packed before images were signed, and has to be packed again"
        ));
    }
    let (manifest, _) = crate::stamp::signed_as::<platform::release::extension::Manifest>(
        &extension.manifest,
        &extension.signature,
        extension.certificate.as_deref(),
        known,
    )?;
    contents(extension, manifest)
}

/// Admission to a composition is narrower than filing an extension.
/// Its project must be the one this organization chose for the release.
pub(crate) fn check_for(
    extension: &layout::Extension,
    trust: &platform::pki::Anchors,
) -> Result<(), String> {
    let key = match extension.certificate.as_deref() {
        Some(bytes) => {
            std::str::from_utf8(bytes).map_err(|_| "the release key's certificate isn't text")?
        }
        None => &trust.release,
    };
    let manifest = platform::attest::verify_signed_rooted(
        &extension.manifest,
        &extension.signature,
        key,
        trust
            .release_root
            .as_deref()
            .ok_or("missing project root")?,
    )?;
    contents(extension, manifest).map(|_| ())
}

fn contents(
    extension: &layout::Extension,
    manifest: platform::release::extension::Manifest,
) -> Result<platform::release::extension::Manifest, String> {
    let name = &extension.name;
    if manifest.extension.name != *name {
        return Err(format!("the image {name}'s manifest isn't one for {name}"));
    }
    comes_to_root(extension, &manifest)?;
    // Each plugin's declaration the manifest vouches for, by its plugin's
    // name: the files of the image's plugins/ folder.
    let folder = format!("/extensions/{name}/plugins/");
    let vouched: Vec<(&str, &[u8; 32])> = manifest
        .files
        .iter()
        .filter_map(|file| {
            let inside = file.path.strip_prefix(&folder)?;
            Some((platform::plugin::named(inside)?, &file.hash))
        })
        .collect();
    for (plugin, text) in &extension.declarations {
        match vouched.iter().find(|(vouched, _)| vouched == plugin) {
            Some((_, hash)) if **hash == platform::attest::sha256(text) => {}
            Some(_) => {
                return Err(format!(
                    "the image {name}'s declaration of {plugin} isn't the one its project signed"
                ));
            }
            None => {
                return Err(format!(
                    "the image {name} declares {plugin}, which its project didn't sign"
                ));
            }
        }
    }
    if let Some((plugin, _)) = vouched.iter().find(|(plugin, _)| {
        !extension
            .declarations
            .iter()
            .any(|(held, _)| held == plugin)
    }) {
        return Err(format!(
            "the image {name} leaves out its declaration of {plugin}, which its project signed"
        ));
    }
    Ok(manifest)
}

/// Whether `image`'s extension is its EROFS image, zeros to a block, then
/// the tree that comes to the root hash `manifest` gives.
fn comes_to_root(
    image: &layout::Extension,
    manifest: &platform::release::extension::Manifest,
) -> Result<(), String> {
    let name = &image.name;
    let size = usize::try_from(manifest.size).map_err(|_| "too large".to_owned())?;
    let at = size
        .checked_next_multiple_of(controllers::verity::BLOCK)
        .ok_or("the extension is too large")?;
    let bytes = &image.extension;
    let tree = bytes
        .get(..at)
        .filter(|_| bytes[size..at].iter().all(|&byte| byte == 0))
        .and_then(|padded| controllers::verity::tree(padded, platform::attest::sha256).ok())
        .filter(|tree| tree.root == manifest.extension.hash && bytes[at..] == tree.bytes);
    match tree {
        Some(_) => Ok(()),
        None => Err(format!(
            "the image {name} doesn't come to the root hash its manifest gives"
        )),
    }
}

/// Writes `plugin`'s image to the file at `path`, making its directory.
pub fn write(path: &Path, extension: &layout::Extension) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    }
    fs::write(path, extension.write(platform::attest::sha256))
        .map_err(|err| format!("{}: {err}", path.display()))
}

/// The plugin image in the file at `path`.
pub fn read(path: &Path) -> Result<layout::Extension, String> {
    let tar = fs::read(path).map_err(|err| format!("{}: {err}", path.display()))?;
    layout::Extension::read(&tar, platform::attest::sha256)
        .map_err(|why| format!("{}: {why}", path.display()))
}

/// What adding extensions makes of an image: the image, with each
/// extension's pin and its plugins' declarations in its stamp place, and
/// what the stamp adds to the release.
#[derive(Debug, PartialEq, Eq)]
pub struct Added {
    pub image: Vec<u8>,
    /// Each extension, by name, as it goes on an extensions partition, for
    /// the release to carry after the image's own.
    pub extensions: Vec<(String, Vec<u8>)>,
    /// Each extension by its root hash and each file in them, for the
    /// stamp to name, as the release manifest names the release's.
    pub pins: Vec<platform::release::Extension>,
    pub files: Vec<File>,
    /// Each plugin as the image now declares it.
    pub declarations: Vec<Declaration>,
}

/// Read the complete program set before composing additions or showing
/// the release to a person. Repeated archive entries matter here. Hiding
/// a duplicate could hide the very writer a new program would displace.
pub(super) fn programs(
    image: &[u8],
    place: &Range<usize>,
    stamped: bool,
) -> Result<Vec<(Declaration, bool)>, String> {
    use platform::plugin::inventory::{ADDITIONS, BASE, Manifest};
    let mut base = Manifest::default();
    let mut additions = Manifest::default();
    let mut expected_base = None;
    let mut expected_additions = None;
    let mut names = std::collections::BTreeSet::new();
    let mut programs = Vec::new();
    for (entry, at) in platform::release::entries(image, "etc/") {
        let added = place.contains(&at.start);
        let bytes = &image[at];
        match entry.as_str() {
            BASE if !added && expected_base.is_none() => expected_base = Some(bytes),
            ADDITIONS if added && stamped && expected_additions.is_none() => {
                expected_additions = Some(bytes)
            }
            BASE | ADDITIONS => return Err(format!("unexpected or repeated {entry}")),
            _ => {
                let Some(file) = entry.strip_prefix("etc/plugins/") else {
                    continue;
                };
                let name = platform::plugin::named(file)
                    .ok_or_else(|| format!("invalid program file {file}"))?;
                if !names.insert(name.to_owned()) {
                    return Err(format!("repeated program {name}"));
                }
                let list = if added { &mut additions } else { &mut base };
                list.record(name, bytes)?;
                let text = std::str::from_utf8(bytes).map_err(|_| format!("{entry} isn't text"))?;
                let program = Declaration::parse(name, text)
                    .map_err(|why| format!("the boot image's {name}: {why}"))?;
                program.check_roles()?;
                programs.push((program, added));
            }
        }
    }
    if expected_base != Some(base.encode().as_bytes()) {
        return Err("the boot image differs from its base program inventory".into());
    }
    if stamped && expected_additions != Some(additions.encode().as_bytes()) {
        return Err("the boot image differs from its added program inventory".into());
    }
    Ok(programs)
}

/// `image`, a generic image, with `extensions` added: each checked
/// against its manifest's root hash and pinned after the extensions the
/// image pins, on the same extensions partition, and each plugin it
/// declares declared with its user and extension, all in the image's
/// stamp place. An extension may not take a name the image's has, nor a
/// plugin a name or a user the image or another plugin has, or a store
/// type another plugin writes: plugins may share a namespace, never a type.
///
/// This computes an image layout. Its output has no signing authority.
/// [`crate::stamp::Prepared`] checks the provenance of each input and owns
/// the layout it submits to review.
pub fn add(image: &[u8], extensions: &[layout::Extension]) -> Result<Added, String> {
    let place = platform::release::stamp_place(image).ok_or(
        "the boot image has no stamp place, so it takes no images: it was built before them",
    )?;
    if !platform::release::unstamped(&image[place.clone()]) {
        return Err("the boot image has images added already".to_owned());
    }
    let mut declared: Vec<_> = programs(image, &place, false)?
        .into_iter()
        .map(|(program, _)| program)
        .collect();
    let mut out = Added {
        image: image.to_vec(),
        extensions: Vec::new(),
        pins: Vec::new(),
        files: Vec::new(),
        declarations: Vec::new(),
    };
    // Every stamped image must state what was added, even if nothing was.
    if extensions.is_empty() {
        return embed(out, place, Vec::new());
    }
    let board_text = platform::release::file(image, crate::board::FILE)
        .and_then(|at| std::str::from_utf8(&image[at]).ok())
        .ok_or("the boot image holds no board file")?;
    let board = crate::board::Board::parse(board_text).map_err(|_| "its board file isn't one")?;
    let half = board.layout.extensions;
    let mut pins = platform::release::pins(image)?;

    // The directories, which may be there already, and for each plugin
    // image, its pin and the directory its extension is mounted on, since
    // the root is read-only, then each plugin's declaration.
    let mut entries: Vec<(String, u32, Vec<u8>)> = vec![
        ("etc/extensions".to_owned(), 0o040755, Vec::new()),
        ("etc/plugins".to_owned(), 0o040755, Vec::new()),
        ("extensions".to_owned(), 0o040755, Vec::new()),
    ];
    for image in extensions {
        let name = &image.name;
        let manifest = std::str::from_utf8(&image.manifest)
            .ok()
            .and_then(platform::release::extension::Manifest::decode)
            .filter(|manifest| manifest.extension.name == *name)
            .ok_or_else(|| format!("the image {name}'s manifest isn't one for {name}"))?;
        if pins.iter().any(|pin| pin.name == *name) {
            return Err(format!("the boot image has an image {name} already"));
        }
        comes_to_root(image, &manifest)?;
        let offset = pins
            .iter()
            .map(|pin| pin.offset + pin.length())
            .max()
            .unwrap_or(0)
            .next_multiple_of(EXTENSION_ALIGNMENT);
        let pin = Pin {
            name: name.clone(),
            hash: manifest.extension.hash,
            size: manifest.size,
            offset,
        };
        if offset + pin.length() > half {
            return Err(format!(
                "the image {name} doesn't fit on an extensions partition of {} MiB after the boot image's own",
                half >> 20
            ));
        }
        entries.push((
            format!("etc/extensions/{name}"),
            0o100444,
            format!(
                "hash: {}\nsize: {}\noffset: {offset}\n",
                platform::release::hex(&pin.hash),
                pin.size
            )
            .into_bytes(),
        ));
        entries.push((format!("extensions/{name}"), 0o040755, Vec::new()));
        for (plugin, text) in &image.declarations {
            let text = std::str::from_utf8(text)
                .map_err(|_| format!("the program {plugin}'s declaration isn't text"))?;
            let declaration = accepted(plugin, name, text)?;
            for other in &declared {
                if other.name == declaration.name {
                    return Err(format!(
                        "the boot image declares a program {plugin} already"
                    ));
                }
                if other.user == declaration.user {
                    return Err(format!(
                        "the program {plugin} would run as user {}, as {} does",
                        declaration.user, other.name
                    ));
                }
                if let Some((namespace, r#type)) = declaration
                    .types
                    .iter()
                    .find(|written| other.types.contains(written))
                {
                    return Err(format!(
                        "the program {plugin} would write {namespace}/{type}, which {} writes",
                        other.name
                    ));
                }
            }
            entries.push((
                format!("etc/plugins/{plugin}.yaml"),
                0o100444,
                declaration.encode().into_bytes(),
            ));
            declared.push(declaration.clone());
            out.declarations.push(declaration);
        }
        pins.push(pin);
        out.extensions.push((name.clone(), image.extension.clone()));
        out.pins.push(manifest.extension);
        out.files.extend(manifest.files);
    }
    // The release as it will run: the boot image's programs and every
    // image's, each read and wait met, nothing produced twice, no loop of
    // waits, and each on a board that carries what it needs of one.
    let (programs, _) = platform::plugin::satisfied::programs(&declared);
    let mut found: Vec<String> = platform::plugin::satisfied::satisfied(&programs)
        .iter()
        .map(ToString::to_string)
        .collect();
    // Each added image's programs reach only what this release holds, the
    // images added with it included; the base image's reach the tree's
    // build checked, against every program and extension there is.
    let added: Vec<&str> = out.declarations.iter().map(|d| d.name.as_str()).collect();
    found.extend(
        platform::plugin::satisfied::unreached(&declared)
            .iter()
            .filter(|(program, _)| added.contains(&program.as_str()))
            .map(platform::plugin::satisfied::unreached_said),
    );
    found.extend(
        declared
            .iter()
            .flat_map(|declaration| declaration.unmet_on(board_text)),
    );
    if !found.is_empty() {
        return Err(format!("the release doesn't hold: {}", found.join("; ")));
    }
    embed(out, place, entries)
}

/// Measure the declarations as they will appear on the node, including
/// the user and extension assigned during composition. The organization
/// signs this list and the files together when it signs the boot image.
fn embed(
    mut out: Added,
    place: Range<usize>,
    mut entries: Vec<(String, u32, Vec<u8>)>,
) -> Result<Added, String> {
    let mut additions = platform::plugin::inventory::Manifest::default();
    for (path, _, contents) in &entries {
        if let Some(file) = path.strip_prefix("etc/plugins/") {
            let name = platform::plugin::named(file)
                .ok_or_else(|| format!("invalid program file {file}"))?;
            additions.record(name, contents)?;
        }
    }
    entries.push((
        platform::plugin::inventory::ADDITIONS.to_owned(),
        0o100444,
        additions.encode().into_bytes(),
    ));
    let entries: Vec<(&str, u32, &[u8])> = entries
        .iter()
        .map(|(name, mode, data)| (name.as_str(), *mode, data.as_slice()))
        .collect();
    let archive = platform::release::archive(&entries);
    if archive.len() > place.len() {
        return Err(format!(
            "the images' pins and declarations are {} bytes, more than the {} the boot image's stamp place holds",
            archive.len(),
            place.len()
        ));
    }
    out.image[place.start..place.start + archive.len()].copy_from_slice(&archive);
    Ok(out)
}

/// What `declaration` grants its plugin, a line each, for an organization
/// to read before it accepts it.
pub fn grants(declaration: &Declaration) -> Vec<String> {
    let mut lines = vec![format!(
        "runs {}{} as user {}",
        declaration.path,
        if declaration.args.is_empty() {
            String::new()
        } else {
            format!(" {}", declaration.args.join(" "))
        },
        declaration.user
    )];
    let mut list = |what: &str, values: &[String]| {
        if !values.is_empty() {
            lines.push(format!("{what} {}", values.join(", ")));
        }
    };
    list("in the groups", &declaration.groups);
    list("with the capabilities", &declaration.capabilities);
    let types: Vec<String> = declaration
        .types
        .iter()
        .map(|(namespace, r#type)| format!("{namespace}/{type}"))
        .collect();
    list(
        "provides installation prerequisites",
        &declaration.prerequisites,
    );
    list("may hold for cleanup", &declaration.cleanup);
    list("serves directly", &declaration.serves);
    list("judges configuration in", &declaration.judges);
    list("the only writer of", &types);
    list("applying, as a client with", &declaration.permissions);
    list("writing", &declaration.writable);
    list("writing, without Landlock,", &declaration.unguarded);
    list("requesting Landlock write access to", &declaration.sandbox);
    if let Some(path) = &declaration.probes {
        lines.push(format!("loading probes from {path}"));
    }
    for (program, category, name) in &declaration.probe {
        lines.push(format!("attaching {program} to {category}/{name}"));
    }
    // A program that makes mounts runs without Landlock. Its reach list
    // describes intended connections and cannot promise isolation.
    lines.push(if declaration.mounts != platform::plugin::Mounts::No {
        format!(
            "runs without Landlock and declares connections to {}",
            if declaration.reach.is_empty() {
                "no programs".to_owned()
            } else {
                declaration.reach.join(", ")
            }
        )
    } else if declaration.reach.is_empty() {
        "reaches nothing".to_owned()
    } else {
        format!("reaches {}", declaration.reach.join(", "))
    });
    if !declaration.bind.is_empty() {
        let ports: Vec<String> = declaration.bind.iter().map(ToString::to_string).collect();
        lines.push(format!(
            "binding only {}, and connecting to nothing",
            ports.join(", ")
        ));
    }
    if let Some(bytes) = declaration.memory {
        lines.push(format!(
            "using at most {} of memory",
            platform::plugin::size(bytes)
        ));
    }
    if let Some(quota) = declaration.cpu {
        lines.push(format!(
            "using at most {} CPU",
            platform::plugin::cpus(quota)
        ));
    }
    match declaration.mounts {
        platform::plugin::Mounts::No => {}
        platform::plugin::Mounts::Own => {
            lines.push("mounting in a mount namespace of its own".to_owned())
        }
        platform::plugin::Mounts::Shared => lines.push("mounting for every program".to_owned()),
    }
    if declaration.early {
        lines.push("starting before the disk keys are locked".to_owned());
    }
    if declaration.delegate {
        lines.push("applying intents for its callers, with their permissions".to_owned());
    }
    lines
}

/// `node` with its modes made plain: directories 0755, files 0755 or 0644.
fn plainly(node: Node) -> Node {
    match node {
        Node::Directory(_, entries) => Node::Directory(
            0o755,
            entries
                .into_iter()
                .map(|(name, node)| (name, plainly(node)))
                .collect::<BTreeMap<_, _>>(),
        ),
        Node::File(mode, bytes) => Node::File(if mode & 0o111 != 0 { 0o755 } else { 0o644 }, bytes),
        link => link,
    }
}

/// Whether `name` can name a plugin or an extension: a directory's name,
/// with no whitespace.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(|c: char| c == '/' || c.is_whitespace())
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

    use platform::release::layout;

    use super::{USERS, accepted, add, checked, grants, pack, packer, user};
    use crate::ceremony::Ceremony;

    /// A project, made once for these tests, whose release key signs what
    /// they pack.
    fn project() -> &'static Ceremony {
        static PROJECT: std::sync::OnceLock<Ceremony> = std::sync::OnceLock::new();
        PROJECT.get_or_init(|| made("project"))
    }

    /// A ceremony of its own, in a new directory, `name`.
    fn made(name: &str) -> Ceremony {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-extension-{name}-{}"),
            std::process::id(),
            name = name
        ));
        let _ = fs::remove_dir_all(&dir);
        let ceremony = Ceremony::new(&dir);
        ceremony.make().unwrap();
        ceremony
    }

    /// The `public/` folders `ceremonies` publish, as a home knows them.
    fn known(ceremonies: &[&Ceremony]) -> Vec<PathBuf> {
        ceremonies
            .iter()
            .map(|ceremony| ceremony.dir.join("public"))
            .collect()
    }

    /// The hole Design found: on the patch as it stood, a signed pack whose
    /// declaration layer was changed after packing still checked (this test
    /// asserted `is_ok()` then, and passed). Each declaration layer is
    /// now held to what the signed manifest vouches for.
    #[test]
    fn a_declaration_layer_changed_added_or_left_out_is_refused() {
        let dir = source(
            "hole",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\n",
        );
        let packed = pack(&dir, project()).unwrap();
        let known = known(&[project()]);
        let through_file = |extension: &layout::Extension| {
            let tar = extension.write(platform::attest::sha256);
            let read = layout::Extension::read(&tar, platform::attest::sha256).unwrap();
            checked(&read, &known)
        };
        assert!(through_file(&packed).is_ok());
        let mut changed = packed.clone();
        changed.declarations[0].1 = b"description: a plugin for the test\npath: /extensions/agent/bin/agent\ncapability:\n  - NET_ADMIN\n".to_vec();
        let mut added = packed.clone();
        added.declarations.push((
            "watch".to_owned(),
            b"description: x\npath: /extensions/agent/bin/agent\n".to_vec(),
        ));
        let mut missing = packed.clone();
        missing.declarations.clear();
        let mut flipped = packed.clone();
        flipped.extension[0] ^= 1;
        for (extension, says) in [
            (
                &changed,
                "the image agent's declaration of agent isn't the one its project signed",
            ),
            (
                &added,
                "the image agent declares watch, which its project didn't sign",
            ),
            (
                &missing,
                "the image agent leaves out its declaration of agent, which its project signed",
            ),
            (
                &flipped,
                "the image agent doesn't come to the root hash its manifest gives",
            ),
        ] {
            assert_eq!(through_file(extension).unwrap_err(), says);
        }
    }

    #[test]
    fn packing_needs_the_projects_release_key() {
        let folder = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-extension-nokey-{}"),
            std::process::id()
        ));
        let says = format!(
            concat!(
                "packing an image needs its project's release key, in {}: an image is signed with its project's release key; ",
                env!("CLI"),
                " project ceremony founds a project, and ",
                env!("CLI"),
                " unlock --project opens a sealed one"
            ),
            folder.display()
        );
        assert_eq!(packer(None, &folder).map(drop).unwrap_err(), says);
        // A project someone else published, filed with its public part alone.
        assert_eq!(
            packer(Some(Ceremony::new(&folder)), &folder)
                .map(drop)
                .unwrap_err(),
            says
        );
        assert!(packer(Some(made("packer")), &folder).is_ok());
    }

    #[test]
    fn a_packed_image_is_signed_by_its_project_and_checked_as_a_release_is() {
        let dir = source(
            "signed",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\n",
        );
        let packed = pack(&dir, project()).unwrap();
        let manifest = checked(&packed, &known(&[project()])).unwrap();
        assert_eq!(manifest.extension.name, "agent");
        // It reads back signed, from its file.
        let read = layout::Extension::read(
            &packed.write(platform::attest::sha256),
            platform::attest::sha256,
        )
        .unwrap();
        assert_eq!(read, packed);

        // The signature leaves the root hash as it was: it comes from the
        // extension layer alone.
        let unsigned = layout::Extension {
            signature: Vec::new(),
            certificate: None,
            ..packed.clone()
        };
        let root = |extension: &layout::Extension| {
            platform::release::extension::Manifest::decode(
                std::str::from_utf8(&extension.manifest).unwrap(),
            )
            .unwrap()
            .extension
            .hash
        };
        assert_eq!(root(&unsigned), root(&packed));
        assert_eq!(
            layout::Extension::read(
                &unsigned.write(platform::attest::sha256),
                platform::attest::sha256
            )
            .unwrap()
            .extension,
            packed.extension
        );

        // Each refusal, as add and stamp say it after the file's name.
        let mut changed = packed.clone();
        let last = changed.manifest.len() - 2;
        changed.manifest[last] ^= 1;
        let other = made("other");
        let theirs = pack(&dir, &other).unwrap();
        for (extension, known, says) in [
            (
                &unsigned,
                known(&[project()]),
                "the image agent carries no signature: it was packed before images were signed, and has to be packed again",
            ),
            (
                &changed,
                known(&[project()]),
                "its project didn't sign it: no project root or release key in this home vouches for the key that did",
            ),
            (
                &theirs,
                known(&[project()]),
                "its project didn't sign it: no project root or release key in this home vouches for the key that did",
            ),
            (
                &packed,
                Vec::new(),
                "there's no project or organization in this home to check its signature against",
            ),
        ] {
            assert_eq!(checked(extension, &known).unwrap_err(), says);
        }
        // Another project's image passes where that project is known.
        assert!(checked(&theirs, &known(&[project(), &other])).is_ok());
        let _ = fs::remove_dir_all(&other.dir);
    }

    /// A plugin's directory, `agent`, in a new directory of its own.
    fn source(test: &str, declaration: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!(
                concat!(env!("CLI"), "-extension-{test}-{}"),
                std::process::id(),
                test = test
            ))
            .join("agent");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::create_dir_all(dir.join("plugins")).unwrap();
        fs::write(dir.join("bin/agent"), b"\x7fELF an agent").unwrap();
        fs::set_permissions(dir.join("bin/agent"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(dir.join("plugins/agent.yaml"), declaration).unwrap();
        dir
    }

    #[test]
    fn a_plugin_is_given_a_user_by_its_name_apart_from_the_built_in_ones() {
        assert_eq!(user("agent"), user("agent"));
        assert_ne!(user("agent"), user("runtime"));
        assert!(USERS.contains(&user("agent")));
        let accepted = accepted(
            "agent",
            "agent",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\ntype:\n  - agent.Thing.v1.state\n",
        )
        .unwrap();
        assert_eq!(accepted.user, user("agent"));
        assert_eq!(accepted.extension.as_deref(), Some("agent"));
    }

    #[test]
    fn the_grant_to_judge_is_visible_before_stamping() {
        let request = |fields: &str| {
            accepted(
                "agent",
                "agent",
                &format!(
                    "description: a test judge\npath: /extensions/agent/bin/agent\n{fields}\n"
                ),
            )
        };
        let d = request("judge:\n  - lab.remote").unwrap();
        assert!(grants(&d).contains(&"judges configuration in lab.remote".to_owned()));
        assert_eq!(
            d.types,
            [(
                "lab.remote".to_owned(),
                "lab.remote.Verdict.v1.state".to_owned()
            )]
        );
        assert_eq!(
            platform::plugin::Declaration::parse("agent", &d.encode()).unwrap(),
            d
        );
        assert!(
            request("type:\n  - lab.remote.Verdict.v1.state")
                .unwrap_err()
                .contains("declare judge")
        );
    }

    #[test]
    fn an_author_names_neither_the_user_nor_the_extension() {
        for line in ["user: 1000\n", "extension: cuda\n"] {
            let text = format!(
                "description: a plugin for the test\npath: /extensions/agent/bin/agent\n{line}"
            );
            let refused = accepted("agent", "agent", &text).unwrap_err();
            assert!(refused.contains("which the stamp gives it"), "{refused}");
        }
        // Nor a program outside its extension, nor a refused capability.
        assert!(
            accepted(
                "agent",
                "agent",
                "description: a plugin for the test\npath: /bin/plugins/network\n"
            )
            .is_err()
        );
        let text = "description: a plugin for the test\npath: /extensions/agent/bin/agent\ncapability:\n  - SYS_MODULE\n";
        assert!(accepted("agent", "agent", text).is_err());
    }

    #[test]
    fn a_directory_packs_to_the_same_image_each_time_and_reads_back() {
        let dir = source(
            "same",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\n",
        );
        let plugin = pack(&dir, project()).unwrap();
        // The same image each time; its signature, ECDSA's, is drawn anew,
        // as a release's is.
        let again = pack(&dir, project()).unwrap();
        assert_eq!(
            layout::Extension {
                signature: plugin.signature.clone(),
                ..again
            },
            plugin
        );
        assert_eq!(plugin.name, "agent");
        assert_eq!(
            plugin.declarations,
            [(
                "agent".to_owned(),
                b"description: a plugin for the test\npath: /extensions/agent/bin/agent\n".to_vec()
            )]
        );
        let manifest = platform::release::extension::Manifest::decode(
            std::str::from_utf8(&plugin.manifest).unwrap(),
        )
        .unwrap();
        let paths: Vec<&str> = manifest
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(
            paths,
            [
                "/extensions/agent/bin/agent",
                "/extensions/agent/plugins/agent.yaml"
            ]
        );
        // The extension is its image, then a tree that comes to the root.
        let size = manifest.size as usize;
        let tree =
            controllers::verity::tree(&plugin.extension[..size], platform::attest::sha256).unwrap();
        assert_eq!(tree.root, manifest.extension.hash);
        assert_eq!(&plugin.extension[size..], tree.bytes.as_slice());
        let tar = plugin.write(platform::attest::sha256);
        assert_eq!(
            layout::Extension::read(&tar, platform::attest::sha256),
            Ok(plugin)
        );
    }

    #[test]
    fn a_plugin_must_run_a_program_its_extension_holds() {
        let dir = source(
            "missing",
            "description: a plugin for the test\npath: /extensions/agent/bin/other\n",
        );
        let refused = pack(&dir, project()).unwrap_err();
        assert!(refused.contains("isn't a file in"), "{refused}");
        let dir = source(
            "plain",
            "description: a plugin for the test\npath: /extensions/agent/plugins/agent\n",
        );
        assert!(
            pack(&dir, project()).is_err(),
            "a file that isn't executable"
        );
        let dir = source(
            "none",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\n",
        );
        // One that declares none, such as libraries alone.
        fs::remove_file(dir.join("plugins/agent.yaml")).unwrap();
        assert!(pack(&dir, project()).unwrap().declarations.is_empty());
        fs::remove_dir(dir.join("plugins")).unwrap();
        assert!(pack(&dir, project()).unwrap().declarations.is_empty());
    }

    /// A generic image's initramfs, as far as accepting looks: QEMU's
    /// board, the network plugin's declaration, the fixture extension's
    /// pin, `extra` entries, and then the stamp place.
    fn image(extra: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let board = b"cmdline: console=ttyAMA0\npartition:\n  boot: 256MiB\n  extensions-a: 128MiB\n  extensions-b: 128MiB\n";
        let network = b"description: a plugin for the test\npath: /bin/plugins/network\nuser: 1006\ntype:\n  - network.Link.v1.state\n";
        let pin = format!("hash: {}\nsize: 8192\n", "ab".repeat(32));
        let mut entries: Vec<(&str, u32, &[u8])> = vec![
            ("etc/board", 0o100444, board),
            ("etc/plugins/network.yaml", 0o100444, network),
            ("etc/extensions/fixture", 0o100444, pin.as_bytes()),
        ];
        entries.extend(extra);
        let mut base = platform::plugin::inventory::Manifest::default();
        for (path, _, bytes) in &entries {
            if let Some(file) = path.strip_prefix("etc/plugins/") {
                base.record(platform::plugin::named(file).unwrap(), bytes)
                    .unwrap();
            }
        }
        let list = base.encode();
        entries.push((platform::plugin::inventory::BASE, 0o100444, list.as_bytes()));
        let mut image = b"MZ the kernel ".to_vec();
        image.resize(16, 0);
        image.extend(platform::release::archive(&entries));
        image.extend(platform::release::stamp_place_built());
        image.extend(b"the rest of the kernel");
        image
    }

    #[test]
    fn stamping_always_accounts_for_both_program_lists() {
        use platform::plugin::inventory::{ADDITIONS, BASE, Manifest};
        let mut generic = image(&[]);
        let stamped = add(&generic, &[]).unwrap().image;
        let at = platform::release::file(&stamped, ADDITIONS).unwrap();
        assert!(
            platform::release::stamp_place(&stamped)
                .unwrap()
                .contains(&at.start)
        );
        assert_eq!(&stamped[at], Manifest::default().encode().as_bytes());
        let base = platform::release::file(&generic, BASE).unwrap();
        assert_eq!(&generic[base.clone()], &stamped[base.clone()]);
        generic[base.start] ^= 1;
        assert!(add(&generic, &[]).is_err());
        let reserved = image(&[(ADDITIONS, 0o100444, b"count: 0\n")]);
        assert!(add(&reserved, &[]).is_err());
    }

    #[test]
    fn two_extra_archive_entries_cannot_hide_each_other() {
        let mut generic = image(&[]);
        let program = b"description: Another program\npath: /bin/meter\nuser: 1500\n";
        let extra = ("etc/plugins/meter.yaml", 0o100444, program.as_slice());
        generic.extend(platform::release::archive(&[extra, extra]));
        let why = add(&generic, &[]).unwrap_err();
        assert!(why.contains("repeated program meter"), "{why}");
    }

    #[test]
    fn review_lists_probe_and_write_grants_and_reports_unfenced_reach() {
        let mut program = accepted(
            "agent",
            "agent",
            "description: a meter\npath: /extensions/agent/bin/agent\nsandbox:\n  - /proc/self/task\nprobes: /extensions/agent/meter.o\nprobe:\n  - meter:net/ingress\n",
        ).unwrap();
        let reviewed = grants(&program);
        assert!(reviewed.iter().any(|line| line.contains("/proc/self/task")));
        assert!(
            reviewed
                .iter()
                .any(|line| line.contains("/extensions/agent/meter.o"))
        );
        assert!(
            reviewed
                .iter()
                .any(|line| line.contains("meter to net/ingress"))
        );
        program.mounts = platform::plugin::Mounts::Own;
        let reviewed = grants(&program);
        assert!(
            reviewed
                .iter()
                .any(|line| line.contains("without Landlock"))
        );
        assert!(!reviewed.iter().any(|line| line == "reaches nothing"));
    }

    #[test]
    fn adding_pins_the_extension_after_the_images_own_and_declares_its_plugins() {
        let dir = source(
            "accept",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\ntype:\n  - agent.Thing.v1.state\n",
        );
        let plugin = pack(&dir, project()).unwrap();
        let generic = image(&[]);
        let accepted = add(&generic, std::slice::from_ref(&plugin)).unwrap();
        assert_eq!(accepted.image.len(), generic.len());
        let place = platform::release::stamp_place(&accepted.image).unwrap();
        let found = super::programs(&accepted.image, &place, true).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[1], (accepted.declarations[0].clone(), true));
        // A stamped release remains stamped even if someone removes all
        // the added declarations and the list together.
        assert!(super::programs(&generic, &place, true).is_err());
        assert_eq!(
            platform::release::stamp_place(&accepted.image),
            platform::release::stamp_place(&generic)
        );

        // Pinned on the next MiB after the fixture's 3 blocks.
        let pins = platform::release::pins(&accepted.image).unwrap();
        let agent = pins.iter().find(|pin| pin.name == "agent").unwrap();
        assert_eq!(agent.offset, 1 << 20);
        assert_eq!(accepted.pins[0].hash, agent.hash);
        assert_eq!(
            accepted.extensions,
            [("agent".to_owned(), plugin.extension.clone())]
        );
        let paths: Vec<&str> = accepted
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(
            paths,
            [
                "/extensions/agent/bin/agent",
                "/extensions/agent/plugins/agent.yaml"
            ]
        );

        // Declared with the user the stamp gives it, in its extension.
        let at = platform::release::file(&accepted.image, "etc/plugins/agent.yaml").unwrap();
        let mut additions = platform::plugin::inventory::Manifest::default();
        additions
            .record("agent", &accepted.image[at.clone()])
            .unwrap();
        let list = platform::release::file(&accepted.image, platform::plugin::inventory::ADDITIONS)
            .unwrap();
        assert_eq!(&accepted.image[list], additions.encode().as_bytes());
        let declared = platform::plugin::Declaration::parse(
            "agent",
            std::str::from_utf8(&accepted.image[at]).unwrap(),
        )
        .unwrap();
        assert_eq!(declared.user, user("agent"));
        assert_eq!(declared.extension.as_deref(), Some("agent"));
        assert_eq!(declared.namespaces, ["agent"]);
        assert!(platform::release::file(&accepted.image, "extensions/agent").is_some());
        assert_eq!(accepted.declarations, std::slice::from_ref(&declared));
        assert_eq!(
            grants(&declared),
            [
                format!("runs /extensions/agent/bin/agent as user {}", user("agent")),
                "the only writer of agent/agent.Thing.v1.state".to_owned(),
                "reaches nothing".to_owned(),
            ]
        );

        // What it reaches, binds and uses is shown with the rest.
        let fenced = super::accepted(
            "agent",
            "agent",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\nreach:\n  - state\n  - carrier\nbind:\n  - tcp/80\nmemory: 256MiB\ncpu: 0.5\n",
        )
        .unwrap();
        assert_eq!(
            grants(&fenced)[1..],
            [
                "reaches state, carrier".to_owned(),
                "binding only tcp/80, and connecting to nothing".to_owned(),
                "using at most 256MiB of memory".to_owned(),
                "using at most 0.5 CPU".to_owned(),
            ]
        );

        // Once is all.
        let refused = add(&accepted.image, &[plugin]).unwrap_err();
        assert!(refused.contains("added already"), "{refused}");
    }

    /// An image whose own programs wait on each other in a loop is
    /// refused as it's packed, in words naming each.
    #[test]
    fn packing_refuses_an_image_whose_programs_wait_in_a_loop() {
        let dir = source(
            "loop",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\ntype:\n  - agent.Thing.v1.state\nwait:\n  - other/up\n",
        );
        fs::write(
            dir.join("plugins/other.yaml"),
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\ntype:\n  - other.Thing.v1.state\nwait:\n  - agent/up\n",
        )
        .unwrap();
        assert_eq!(
            pack(&dir, project()).unwrap_err(),
            "the image agent doesn't hold: agent waits on other.Thing.v1.state, in a loop of waits: agent, other; other waits on agent.Thing.v1.state, in a loop of waits: agent, other"
        );
    }

    /// An added image's program that reaches another added one is stamped;
    /// a base program's reach is no business of the stamp's, which the
    /// tree's build checks.
    #[test]
    fn stamping_takes_a_reach_the_release_holds() {
        let dir = source(
            "reaching",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\ntype:\n  - agent.Thing.v1.state\nreach:\n  - network\n",
        );
        assert!(add(&image(&[]), &[pack(&dir, project()).unwrap()]).is_ok());
        // The base reaching what this release doesn't carry, as inference
        // reaches the GPU helper on a board without CUDA: no refusal here.
        let reaching = b"description: a plugin for the test\npath: /bin/plugins/inference\nuser: 1007\nreach:\n  - gpu\n";
        let base = image(&[("etc/plugins/inference.yaml", 0o100444, reaching)]);
        assert!(add(&base, &[pack(&dir, project()).unwrap()]).is_ok());
    }

    /// An added image's program that reaches a program the release doesn't
    /// hold is refused as it's stamped, naming both.
    #[test]
    fn stamping_refuses_an_added_program_that_reaches_nothing() {
        let dir = source(
            "unreached",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\ntype:\n  - agent.Thing.v1.state\nreach:\n  - weather\n",
        );
        assert_eq!(
            add(&image(&[]), &[pack(&dir, project()).unwrap()]).unwrap_err(),
            "the release doesn't hold: agent reaches weather, which no program is"
        );
    }

    /// A release whose programs read what nothing in it produces is refused
    /// as it's stamped, in words naming the program and the want; what an
    /// image's program reads of the boot image's is met.
    #[test]
    fn stamping_refuses_a_release_that_doesnt_hold() {
        let dir = source(
            "unmet",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\ntype:\n  - agent.Thing.v1.state\npermission:\n  - r:weather.Forecast\n",
        );
        assert_eq!(
            add(&image(&[]), &[pack(&dir, project()).unwrap()]).unwrap_err(),
            "the release doesn't hold: agent wants weather.Forecast, which nothing produces"
        );
        let dir = source(
            "met",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\ntype:\n  - agent.Thing.v1.state\npermission:\n  - r:network\n",
        );
        assert!(add(&image(&[]), &[pack(&dir, project()).unwrap()]).is_ok());
        // The platform's want of storage is a wait on storage/opened, which
        // a release with no producer of storage's conditions can't meet.
        let dir = source(
            "storage",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\ntype:\n  - agent.Thing.v1.state\nwait:\n  - storage/opened\n",
        );
        assert_eq!(
            add(&image(&[]), &[pack(&dir, project()).unwrap()]).unwrap_err(),
            "the release doesn't hold: agent wants storage/opened, which nothing produces"
        );
    }

    /// A release with a program whose board line its board doesn't carry
    /// is refused as it's stamped, in words naming the program and the
    /// line; one the board carries is taken.
    #[test]
    fn stamping_refuses_a_program_its_board_doesnt_carry() {
        let dir = source(
            "board",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\nboard:\n  tee: ree\n",
        );
        assert_eq!(
            add(&image(&[]), &[pack(&dir, project()).unwrap()]).unwrap_err(),
            "the release doesn't hold: agent needs board tee: ree, which this board does not carry"
        );
        let dir = source(
            "carried",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\nboard:\n  cmdline: console=ttyAMA0\n",
        );
        assert!(add(&image(&[]), &[pack(&dir, project()).unwrap()]).is_ok());
    }

    #[test]
    fn a_plugin_takes_no_name_type_or_room_another_has() {
        let dir = source(
            "taken",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\ntype:\n  - network.Link.v1.state\n",
        );
        let refused = add(&image(&[]), &[pack(&dir, project()).unwrap()]).unwrap_err();
        assert!(
            refused.contains("would write network/network.Link.v1.state, which network writes"),
            "{refused}"
        );
        // Another type in the same namespace is its own.
        let dir = source(
            "shared",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\ntype:\n  - network.Probe.v1.state\n",
        );
        assert!(add(&image(&[]), &[pack(&dir, project()).unwrap()]).is_ok());

        // `produce` is no key of a declaration any more: refused by name.
        let dir = source(
            "unwanted",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\nproduce: storage\n",
        );
        let refused = pack(&dir, project()).map(|_| ()).unwrap_err();
        assert!(
            refused.contains("produce is no key of a declaration"),
            "{refused}"
        );

        let dir = source(
            "named",
            "description: a plugin for the test\npath: /extensions/agent/bin/agent\n",
        );
        let plugin = pack(&dir, project()).unwrap();
        let declared = image(&[(
            "etc/plugins/agent.yaml",
            0o100444,
            b"description: a plugin for the test\npath: /bin/x\nuser: 1500\n",
        )]);
        let refused = add(&declared, std::slice::from_ref(&plugin)).unwrap_err();
        assert!(
            refused.contains("declares a program agent already"),
            "{refused}"
        );

        // No room after an extension pinned near the partition's end.
        let pin = format!(
            "hash: {}\nsize: 8192\noffset: {}\n",
            "cd".repeat(32),
            127 << 20
        );
        let full = image(&[("etc/extensions/large", 0o100444, pin.as_bytes())]);
        let refused = add(&full, std::slice::from_ref(&plugin)).unwrap_err();
        assert!(refused.contains("doesn't fit"), "{refused}");

        // An extension that isn't the one its manifest names.
        let mut changed = plugin.clone();
        changed.extension[100] ^= 1;
        let refused = add(&image(&[]), &[changed]).unwrap_err();
        assert!(
            refused.contains("doesn't come to the root hash"),
            "{refused}"
        );

        // An image built before the stamp place.
        let refused = add(b"MZ no place", &[plugin]).unwrap_err();
        assert!(refused.contains("no stamp place"), "{refused}");
    }
}
