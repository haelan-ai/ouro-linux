// SPDX-License-Identifier: MPL-2.0

//! `cli project add`: a project someone else published, filed into this
//! home's project folder ([`crate::home::project`]), so an organization
//! here trusts its releases and `release add` takes them.
//!
//! What the project's ceremony published is its `public` folder: its
//! fingerprints, the list of each certificate's SHA-256, signed by its root
//! as `fingerprints.project.sig`, and each certificate the list names.
//! Those are what is read, from a folder or from a web address under which
//! the folder's files are (`main` downloads them as `release add` does),
//! each by its name: the list says which; nothing else the folder holds is
//! read. Each certificate must hash to its line in the list, the list's
//! signature must be its root's, and the release key must be the root's;
//! then the root's SHA-256 must be the one the person gives, or confirms,
//! having had it by another path. Only then is anything written.
//!
//! The root's SHA-256 is written as a node shows its release root, in
//! `trust.Anchors.v1.state`: `sha256:` and lower-case hex, of the
//! certificate's DER.

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::ceremony::{Ceremony, PROJECT};

/// The list of fingerprints, and its root's signature, as the ceremony
/// names them.
const FINGERPRINTS: &str = "fingerprints";
const SIGNATURE: &str = "fingerprints.project.sig";

/// A project's public folder, as read and checked.
#[derive(Debug)]
pub struct Published {
    /// Where it was read from.
    pub source: String,
    fingerprints: String,
    signature: Vec<u8>,
    /// Each certificate the list names, by name, its PEM.
    certificates: Vec<(String, String)>,
    /// Its root's SHA-256, as a node shows it.
    pub root: String,
}

/// The public folder `source` names, a folder here: the `public` folder
/// itself, or the folder that holds it.
pub fn folder(source: &str) -> PathBuf {
    let folder = PathBuf::from(source);
    if !folder.join(FINGERPRINTS).exists() && folder.join("public").join(FINGERPRINTS).exists() {
        folder.join("public")
    } else {
        folder
    }
}

/// Reads and checks the public folder at `source`, a folder here.
pub fn read(source: &str) -> Result<Published, String> {
    let folder = folder(source);
    read_with(source, &|name| {
        let path = folder.join(name);
        fs::read(&path).map_err(|err| format!("{}: {err}", path.display()))
    })
}

/// Reads and checks a public folder whose files `fetch` gives by name.
/// Checked in order: each certificate against its line in the list, the
/// list's signature against the root, the release key against the root.
pub fn read_with(
    source: &str,
    fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<Published, String> {
    let text = |name: &str| {
        fetch(name).and_then(|bytes| {
            String::from_utf8(bytes).map_err(|_| format!("{source}: {name} isn't text"))
        })
    };
    let fingerprints = text(FINGERPRINTS)?;
    let named = named(&fingerprints).map_err(|why| format!("{source}: {why}"))?;
    let mut certificates = Vec::new();
    for (name, listed) in &named {
        let file = format!("{name}.crt");
        let pem = text(&file)?;
        let der = platform::release::der(&pem)
            .ok_or_else(|| format!("{source}: {file} isn't a certificate"))?;
        if &platform::attest::sha256(&der) != listed {
            return Err(format!(
                "{source}: refused: {file} isn't the certificate its fingerprints name"
            ));
        }
        certificates.push((name.clone(), pem));
    }
    let pem = |name: &str| {
        certificates
            .iter()
            .find(|(named, _)| named == name)
            .map(|(_, pem)| pem.as_str())
            .ok_or_else(|| format!("{source}: its fingerprints name no {name}"))
    };
    let root = pem("project-root")?;
    let signature = fetch(SIGNATURE)?;
    platform::attest::verify_ecdsa(fingerprints.as_bytes(), &signature, root).map_err(|why| {
        format!("{source}: refused: its root didn't sign its fingerprints: {why}")
    })?;
    platform::attest::verify_issued(pem("release")?, root)
        .map_err(|why| format!("{source}: refused: its release key isn't its root's: {why}"))?;
    let root = hash(root).ok_or_else(|| format!("{source}: project-root.crt is malformed"))?;
    Ok(Published {
        source: source.to_owned(),
        fingerprints,
        signature,
        certificates,
        root,
    })
}

/// Both ceremonies list SHA-256 fingerprints in the same format.
/// The consumer must validate names before using them as file paths.
pub(crate) fn fingerprints(text: &str) -> impl Iterator<Item = (&str, [u8; 32])> {
    text.lines().filter_map(|line| {
        let (name, value) = line.split_once(": ")?;
        let bytes: Option<Vec<u8>> = value
            .split(':')
            .map(|byte| {
                (byte.len() == 2)
                    .then(|| u8::from_str_radix(byte, 16).ok())
                    .flatten()
            })
            .collect();
        Some((name, bytes?.try_into().ok()?))
    })
}

/// A project must name its root and its release key. Validate every name
/// before reading or writing anything under it.
fn named(text: &str) -> Result<Vec<(String, [u8; 32])>, String> {
    let mut named = Vec::new();
    for (name, sha256) in fingerprints(text) {
        if !plain(name) {
            return Err(format!(
                "refused: its fingerprints name {name:?}, which isn't a certificate's name: lower-case letters, digits and hyphens"
            ));
        }
        named.push((name.to_owned(), sha256));
    }
    for name in PROJECT {
        if !named.iter().any(|(named, _)| named == name) {
            return Err(format!(
                "its fingerprints name no {name}: it isn't a project's public folder"
            ));
        }
    }
    Ok(named)
}

/// Whether `name` is a plain name, as the ceremony names its certificates.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A certificate's SHA-256, of its DER, as a node shows its anchors.
pub fn hash(pem: &str) -> Option<String> {
    platform::release::der(pem).map(|der| {
        format!(
            "sha256:{}",
            platform::release::hex(&platform::attest::sha256(&der))
        )
    })
}

/// `given`, a SHA-256 as a node shows it (`sha256:` and lower-case hex)
/// or as fingerprints list it (upper-case, a colon between bytes), as a
/// node shows it; `None` if it isn't one.
pub fn sha256(given: &str) -> Option<String> {
    let hex: String = given
        .trim()
        .strip_prefix("sha256:")
        .unwrap_or(given.trim())
        .chars()
        .filter(|c| *c != ':')
        .collect::<String>()
        .to_ascii_lowercase();
    (hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit())).then(|| format!("sha256:{hex}"))
}

/// What filing a project into `folder` would replace.
#[derive(Debug, PartialEq, Eq)]
pub enum There {
    /// Nothing: no project there.
    Nothing,
    /// The same project, by its root: filed again, as its maintainer
    /// published it now.
    Same,
    /// Another project, by its root's SHA-256.
    Another(String),
    /// Something that isn't a project filed there: a folder that isn't
    /// empty.
    Other,
}

/// What `folder` holds now, against `published`; refused when it's a
/// project's own folder, its private keys there (or sealed, or on a card),
/// which filing never replaces.
pub fn there(folder: &Path, published: &Published) -> Result<There, String> {
    let ceremony = Ceremony::new(folder);
    if folder.join("private").exists()
        || crate::organization::is_sealed(folder)
        || ceremony.held("project-root").is_some()
    {
        return Err(format!(
            concat!(
                "{} is a project's own, its keys with it: ",
                env!("CLI"),
                " project add files only a project someone else published"
            ),
            folder.display()
        ));
    }
    if !ceremony.exists() {
        let empty = fs::read_dir(folder).map_or(true, |mut entries| entries.next().is_none());
        return Ok(if empty { There::Nothing } else { There::Other });
    }
    let filed = ceremony
        .read("project-root")
        .ok()
        .and_then(|pem| hash(&pem));
    Ok(match filed {
        Some(root) if root == published.root => There::Same,
        Some(root) => There::Another(root),
        None => There::Another("a root that can't be read".to_owned()),
    })
}

/// Files `published` as `folder`, the project's folder: its `public`
/// folder made beside it whole, then put in its place, so a filing that
/// fails leaves what was there.
pub fn file(folder: &Path, published: &Published) -> Result<(), String> {
    let parent = folder.parent().unwrap_or(Path::new("."));
    let name = folder
        .file_name()
        .map_or_else(|| "project".into(), |name| name.to_string_lossy());
    let made = parent.join(format!(".{name}.adding"));
    let aside = parent.join(format!(".{name}.replaced"));
    let failed = |path: &Path, err: std::io::Error| format!("{}: {err}", path.display());
    for path in [&made, &aside] {
        if path.exists() {
            fs::remove_dir_all(path).map_err(|err| failed(path, err))?;
        }
    }
    let public = made.join("public");
    fs::create_dir_all(&public).map_err(|err| failed(&public, err))?;
    let mut files: Vec<(String, Vec<u8>)> = vec![
        (
            FINGERPRINTS.to_owned(),
            published.fingerprints.clone().into(),
        ),
        (SIGNATURE.to_owned(), published.signature.clone()),
    ];
    for (name, pem) in &published.certificates {
        files.push((format!("{name}.crt"), pem.clone().into()));
    }
    for (name, bytes) in files {
        let path = public.join(name);
        fs::write(&path, bytes).map_err(|err| failed(&path, err))?;
    }
    let replacing = folder.exists();
    if replacing {
        fs::rename(folder, &aside).map_err(|err| failed(folder, err))?;
    }
    if let Err(err) = fs::rename(&made, folder) {
        // What was there goes back.
        if replacing {
            let _ = fs::rename(&aside, folder);
        }
        let _ = fs::remove_dir_all(&made);
        return Err(failed(folder, err));
    }
    if aside.exists() {
        fs::remove_dir_all(&aside).map_err(|err| failed(&aside, err))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project's ceremony in a folder of its own, for a test called
    /// `name`.
    fn project(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-project-{}-{}"),
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        Ceremony::new(&dir).make_project(None).unwrap();
        dir
    }

    #[test]
    fn a_published_folder_is_read_and_its_root_shown_as_a_node_shows_it() {
        let dir = project("read");
        // The folder that holds public/, or public/ itself.
        let published = read(&dir.display().to_string()).unwrap();
        let again = read(&dir.join("public").display().to_string()).unwrap();
        assert_eq!(published.root, again.root);
        // As trust.Anchors.v1.state's release-root writes it.
        let root = Ceremony::new(&dir).release_root().unwrap();
        let der = platform::release::der(&root).unwrap();
        assert_eq!(
            published.root,
            format!(
                "sha256:{}",
                platform::release::hex(&platform::attest::sha256(&der))
            )
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_changed_certificate_is_refused_at_its_fingerprint() {
        let dir = project("changed");
        let path = dir.join("public/release.crt");
        let mut pem = fs::read_to_string(&path).unwrap();
        // One character of its body's second line, for another of the
        // same alphabet: still a certificate's text, one byte changed.
        let at = pem.match_indices('\n').nth(1).unwrap().0 + 10;
        let byte = if &pem[at..=at] == "A" { "B" } else { "A" };
        pem.replace_range(at..=at, byte);
        fs::write(&path, pem).unwrap();
        let err = read(&dir.display().to_string()).unwrap_err();
        assert!(
            err.ends_with("refused: release.crt isn't the certificate its fingerprints name"),
            "{err}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_list_its_root_did_not_sign_is_refused() {
        let dir = project("unsigned");
        let other = project("unsigned-other");
        fs::copy(
            other.join("public").join(SIGNATURE),
            dir.join("public").join(SIGNATURE),
        )
        .unwrap();
        let err = read(&dir.display().to_string()).unwrap_err();
        assert!(
            err.contains("its root didn't sign its fingerprints"),
            "{err}"
        );
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&other);
    }

    #[test]
    fn a_release_key_its_root_did_not_certify_is_refused() {
        let dir = project("release");
        let other = project("release-other");
        // Another project's release key, listed and signed by this root:
        // the list is whole and signed, but the key isn't the root's.
        fs::copy(
            other.join("public/release.crt"),
            dir.join("public/release.crt"),
        )
        .unwrap();
        Ceremony::new(&dir).write_fingerprints().unwrap();
        let err = read(&dir.display().to_string()).unwrap_err();
        assert!(err.contains("its release key isn't its root's"), "{err}");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&other);
    }

    #[test]
    fn an_organizations_folder_is_not_a_project() {
        let dir = project("organization-project");
        let organization = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-project-organization-{}"),
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&organization);
        Ceremony::new(&organization)
            .make_organization(&Ceremony::new(&dir), None)
            .unwrap();
        // It lists the project's certificates too, and its own, among
        // them the Secure Boot keys, whose names aren't a project's
        // certificates' (PK, KEK).
        let err = read(&organization.display().to_string()).unwrap_err();
        assert!(
            err.contains("\"PK\", which isn't a certificate's name"),
            "{err}"
        );
        // Its list without them: the project's root never signed it.
        let list = organization.join("public/fingerprints");
        let text = fs::read_to_string(&list).unwrap();
        let kept: String = text
            .lines()
            .filter(|line| !line.starts_with("PK:") && !line.starts_with("KEK:"))
            .map(|line| format!("{line}\n"))
            .collect();
        fs::write(&list, kept).unwrap();
        let err = read(&organization.display().to_string()).unwrap_err();
        assert!(err.contains(SIGNATURE), "{err}");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&organization);
    }

    #[test]
    fn a_card_held_roots_line_names_no_certificate() {
        let list = "ceremony: roots made on a card and kept there, working keys in software\n\
            project-root held: YubiKey 1234567, slot 82, made there: public/project-root.attestation.crt\n\
            date: 1 seconds since 1970, UTC\n";
        let hex = ["AB"; 32].join(":");
        let list = format!(
            concat!(
                "{list}tool: ",
                env!("CLI"),
                " {version}, AWS-LC\nproject-root: {hex}\nrelease: {hex}\n"
            ),
            list = list,
            version = env!("CARGO_PKG_VERSION"),
            hex = hex
        );
        let named = named(&list).unwrap();
        let names: Vec<&str> = named.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, PROJECT);
    }

    #[test]
    fn a_name_with_a_path_in_it_is_refused_before_anything_is_read() {
        let hex = ["AB"; 32].join(":");
        for name in [
            "../../organizations/acme/public/organization-root",
            "/etc/passwd",
            "public/release",
            "Release",
            "",
        ] {
            let list = format!("project-root: {hex}\nrelease: {hex}\n{name}: {hex}\n");
            assert!(named(&list).is_err(), "{name:?} was taken");
            // Nothing is fetched but the list itself.
            let fetched = std::cell::RefCell::new(Vec::new());
            let err = read_with("test", &|file| {
                fetched.borrow_mut().push(file.to_owned());
                match file {
                    "fingerprints" => Ok(list.clone().into_bytes()),
                    _ => Err(format!("{file}: not here")),
                }
            })
            .unwrap_err();
            assert!(err.contains("isn't a certificate's name"), "{err}");
            assert_eq!(fetched.into_inner(), ["fingerprints"]);
        }
    }

    #[test]
    fn a_hash_is_taken_as_a_node_shows_it_or_as_fingerprints_list_it() {
        let lower = format!("sha256:{}", "ab".repeat(32));
        assert_eq!(sha256(&lower).as_deref(), Some(lower.as_str()));
        assert_eq!(
            sha256(&["AB"; 32].join(":")).as_deref(),
            Some(lower.as_str())
        );
        assert_eq!(sha256("sha256:abc"), None);
        assert_eq!(sha256(&format!("sha256:{}", "zz".repeat(32))), None);
    }

    #[test]
    fn filing_puts_the_public_folder_in_place_and_refuses_a_projects_own() {
        let dir = project("file");
        let home = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-project-home-{}"),
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&home);
        let folder = home.join("project");
        let published = read(&dir.display().to_string()).unwrap();
        assert_eq!(there(&folder, &published), Ok(There::Nothing));
        file(&folder, &published).unwrap();
        let filed = Ceremony::new(&folder);
        assert!(filed.exists());
        assert_eq!(
            filed.read("release").unwrap(),
            Ceremony::new(&dir).read("release").unwrap()
        );
        assert!(!folder.join("private").exists());
        // What the list names, and the list and its signature: no more.
        let mut filed: Vec<String> = fs::read_dir(folder.join("public"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        filed.sort();
        assert_eq!(
            filed,
            [
                "fingerprints",
                "fingerprints.project.sig",
                "project-root.crt",
                "release.crt"
            ]
        );
        // Filed again: the same project.
        assert_eq!(there(&folder, &published), Ok(There::Same));
        // Another project: named by its root.
        let other = project("file-other");
        let another = read(&other.display().to_string()).unwrap();
        assert_eq!(
            there(&folder, &another),
            Ok(There::Another(published.root.clone()))
        );
        file(&folder, &another).unwrap();
        assert_eq!(there(&folder, &another), Ok(There::Same));
        assert!(!home.join(".project.replaced").exists());
        assert!(!home.join(".project.adding").exists());
        // The maintainer's own folder is never filed over.
        assert!(there(&dir, &another).is_err());
        // A folder that holds something else is no project; an empty one is
        // nothing.
        fs::remove_dir_all(&folder).unwrap();
        fs::create_dir_all(&folder).unwrap();
        assert_eq!(there(&folder, &another), Ok(There::Nothing));
        fs::write(folder.join("notes"), "mine").unwrap();
        assert_eq!(there(&folder, &another), Ok(There::Other));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&other);
        let _ = fs::remove_dir_all(&home);
    }
}
