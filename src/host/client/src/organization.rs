// SPDX-License-Identifier: MPL-2.0

//! Reading and writing an organization's files, sealed or not. A sealed
//! organization (its folder holds [`SEALED`], `crate::seal`'s file) keeps
//! everything but what's public there, encrypted; once unlocked, a holder,
//! a cli of its own, keeps it open in memory and serves its files on
//! a socket only its owner can reach ([`socket`], in a folder of theirs
//! alone under `/tmp`, since a socket's path is short; nothing on it is
//! readable to anyone else, the folder being theirs alone
//! reach, the folder being theirs alone), sealing again each change, until
//! it's locked or has been idle [`IDLE`]. Everything that reads or writes
//! an organization's private files goes through [`read`] and [`write`], so
//! a plain folder (a development environment's, a test's, xtask's) works
//! as it always did, and a sealed one the same way, once unlocked.

use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crate::seal::{self, FileKey, Files, Slot};

/// The sealed file, in the organization's folder.
pub const SEALED: &str = "sealed";
/// The holder's socket, in the organization's folder.
pub const HOLDER: &str = ".holder";
/// How long an unlocked organization stays open with nothing asked of it.
pub const IDLE: Duration = Duration::from_secs(30 * 60);
/// What stays outside the sealed file, as plain files: what's public.
const PUBLIC: &[&str] = &["public", "releases"];

/// The organization a path is in, and the path within it, when that
/// organization is sealed and the path is one it seals.
fn sealed(path: &Path) -> Option<(PathBuf, String)> {
    let mut organization = path.parent()?;
    loop {
        if organization.join(SEALED).is_file() {
            let inside = path.strip_prefix(organization).ok()?;
            let first = inside.components().next()?.as_os_str().to_str()?;
            if PUBLIC.contains(&first) || first == SEALED || first == HOLDER {
                return None;
            }
            return Some((organization.to_owned(), inside.to_str()?.to_owned()));
        }
        organization = organization.parent()?;
    }
}

/// Whether `organization`'s folder is sealed.
pub fn is_sealed(organization: &Path) -> bool {
    organization.join(SEALED).is_file()
}

/// The bytes at `path`, from the sealed file's holder where it's sealed.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    match sealed(path) {
        None => fs::read(path),
        Some((organization, inside)) => {
            let mut holder = connect(&organization)?;
            writeln!(holder, "read {inside}")?;
            match answer(&mut holder)? {
                Some(bytes) => Ok(bytes),
                None => Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("{}: not in the sealed organization", path.display()),
                )),
            }
        }
    }
}

/// The text at `path`, as [`read`] gives it.
pub fn read_to_string(path: &Path) -> io::Result<String> {
    String::from_utf8(read(path)?).map_err(|_| io::Error::other("it isn't text"))
}

/// Whether there's a file at `path`, sealed or not.
pub fn exists(path: &Path) -> bool {
    match sealed(path) {
        None => path.exists(),
        Some(_) => read(path).is_ok(),
    }
}

/// Writes `bytes` at `path`: into the sealed file where it's sealed, else
/// a plain file, readable by its owner alone when `private`.
pub fn write(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    match sealed(path) {
        None => {
            if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
                fs::create_dir_all(dir)?;
            }
            use std::os::unix::fs::OpenOptionsExt;
            let mut options = fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            if private {
                options.mode(0o600);
            }
            options.open(path)?.write_all(bytes)
        }
        Some((organization, inside)) => {
            let mut holder = connect(&organization)?;
            writeln!(holder, "write {inside} {}", bytes.len())?;
            holder.write_all(bytes)?;
            answer(&mut holder).map(drop)
        }
    }
}

/// Replace a fleet entry without exposing a partially written pin.
/// The caller holds the directory lock. Sealed entries must stay with
/// their holder throughout, including during failures.
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if sealed(path).is_some() {
        return write(path, bytes, true);
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing fleet directory"))?;
    fs::create_dir_all(parent)?;
    use std::os::unix::fs::OpenOptionsExt;
    let temp = path.with_extension(format!("pending-{}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&temp)?;
    let result = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// The names directly in folder `dir`, sealed or not, sorted.
pub fn list(dir: &Path) -> Vec<String> {
    let probe = dir.join("_");
    let mut names: Vec<String> = match sealed(&probe) {
        None => fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect(),
        Some((organization, inside)) => {
            let prefix = inside.strip_suffix('_').unwrap_or(&inside).to_owned();
            ask(&organization, &format!("list {prefix}"))
                .ok()
                .flatten()
                .map(|bytes| {
                    String::from_utf8_lossy(&bytes)
                        .lines()
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        }
    };
    names.sort();
    names.dedup();
    names
}

/// Takes out what's at `path`, a file or, sealed, everything under it.
pub fn remove(path: &Path) -> io::Result<()> {
    match sealed(path) {
        None if path.is_dir() => fs::remove_dir_all(path),
        None => fs::remove_file(path),
        Some((organization, inside)) => ask(&organization, &format!("remove {inside}")).map(drop),
    }
}

/// Moves everything under folder `from` to `to`, in the same organization.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    match sealed(&from.join("_")) {
        None => fs::rename(from, to),
        Some(_) => {
            for name in list(from) {
                let (from, to) = (from.join(&name), to.join(&name));
                if list(&from).is_empty() {
                    write(&to, &read(&from)?, true)?;
                } else {
                    rename(&from, &to)?;
                }
            }
            remove(from)
        }
    }
}

/// Sends `request`, a line, to `organization`'s holder, and gives its
/// answer.
fn ask(organization: &Path, request: &str) -> io::Result<Option<Vec<u8>>> {
    let mut holder = connect(organization)?;
    writeln!(holder, "{request}")?;
    answer(&mut holder)
}

/// Where `organization`'s holder listens: `/tmp/cli-<uid>/<16 hex>`,
/// named by the organization's folder. A socket's path is at most 104
/// bytes on macOS, so not in the folder itself, which a long home can put
/// past it; the folder under `/tmp` is the person's alone, 0700, made
/// that way and refused otherwise, so no one else can reach the holder or
/// stand in for it.
pub fn socket(organization: &Path) -> io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let owner = fs::metadata(organization)?.uid();
    let dir = PathBuf::from(format!(
        concat!("/tmp/", env!("CLI"), "-{owner}"),
        owner = owner
    ));
    match fs::symlink_metadata(&dir) {
        Err(_) => fs::DirBuilder::new().mode(0o700).create(&dir)?,
        Ok(found) => {
            if !found.is_dir() || found.uid() != owner || found.permissions().mode() & 0o077 != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        concat!(
                            "{} isn't a folder of yours alone, so ",
                            env!("CLI"),
                            " won't keep the organization's key behind it"
                        ),
                        dir.display()
                    ),
                ));
            }
        }
    }
    let path = fs::canonicalize(organization)?;
    let name: String = platform::attest::sha256(path.as_os_str().as_encoded_bytes())[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(dir.join(name))
}

/// The holder of `organization`, or why there's none.
fn connect(organization: &Path) -> io::Result<UnixStream> {
    UnixStream::connect(socket(organization)?).map_err(|_| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} is sealed and locked: {} opens it",
                organization.display(),
                unlock_command(organization)
            ),
        )
    })
}

/// The holder's answer: `ok <length>` then the bytes, `none`, or `error
/// <why>`.
fn answer(holder: &mut UnixStream) -> io::Result<Option<Vec<u8>>> {
    let mut reader = BufReader::new(holder);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let line = line.trim_end();
    if let Some(length) = line.strip_prefix("ok ") {
        let length: usize = length.parse().map_err(io::Error::other)?;
        let mut bytes = vec![0; length];
        reader.read_exact(&mut bytes)?;
        return Ok(Some(bytes));
    }
    if line == "none" {
        return Ok(None);
    }
    Err(io::Error::other(
        line.strip_prefix("error ").unwrap_or(line).to_owned(),
    ))
}

/// What opens `folder` when it's sealed, as a person types it: the
/// project's, or that organization's by name.
pub fn unlock_command(folder: &Path) -> String {
    // An organization's folder is in a home's `organizations`; the
    // project's is the home's own `project`, whichever home it's in (a
    // tool may read the person's while CLI_HOME names another).
    let organization = folder
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|parent| parent == "organizations");
    match !organization {
        true => concat!(env!("CLI"), " unlock --project").to_owned(),
        false => format!(
            concat!(env!("CLI"), " unlock --organization {}"),
            folder.file_name().map_or_else(
                || folder.display().to_string(),
                |name| name.to_string_lossy().into_owned()
            )
        ),
    }
}

/// Whether `folder` is sealed and not open now: nothing inside it can be
/// read, or seen to be there, until it's unlocked.
pub fn locked(folder: &Path) -> bool {
    is_sealed(folder) && !unlocked(folder)
}

/// Whether `organization` is open now: its holder answers.
pub fn unlocked(organization: &Path) -> bool {
    connect(organization).is_ok()
}

/// Asks `organization`'s holder to lock it: it forgets the key and goes.
pub fn lock(organization: &Path) -> io::Result<()> {
    let mut holder = connect(organization)?;
    writeln!(holder, "lock")?;
    answer(&mut holder).map(drop)
}

/// The files `organization` would seal: everything in its folder but
/// what's public, by path within it.
pub fn gather(organization: &Path) -> io::Result<Files> {
    fn walk(root: &Path, dir: &Path, files: &mut Files) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let inside = path.strip_prefix(root).map_err(io::Error::other)?;
            let first = inside
                .components()
                .next()
                .and_then(|part| part.as_os_str().to_str())
                .unwrap_or_default();
            if PUBLIC.contains(&first) || first == SEALED || first == HOLDER {
                continue;
            }
            if entry.file_type()?.is_dir() {
                walk(root, &path, files)?;
            } else if entry.file_type()?.is_file() {
                let name = inside
                    .to_str()
                    .ok_or_else(|| io::Error::other("a path isn't text"))?;
                files.insert(name.to_owned(), fs::read(&path)?);
            }
        }
        Ok(())
    }
    let mut files = Files::new();
    walk(organization, organization, &mut files)?;
    Ok(files)
}

/// Seals `organization`'s folder for the first time: its private files
/// into [`SEALED`], opened by `slots` wrapping `key`, read back whole
/// before the plain copies are removed.
pub fn seal_folder(organization: &Path, key: &FileKey, slots: &[Slot]) -> Result<usize, String> {
    if is_sealed(organization) {
        return Err(format!("{} is sealed already", organization.display()));
    }
    let files = gather(organization).map_err(|err| err.to_string())?;
    let sealed = seal::seal(key, slots, &files)?;
    // Read back before anything goes: what was sealed opens whole.
    if seal::open(key, &sealed)? != files {
        return Err("the sealed file didn't read back the same: nothing was changed".to_owned());
    }
    keep(organization, &sealed)?;
    for path in files.keys() {
        let path = organization.join(path);
        fs::remove_file(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    }
    remove_empty(organization);
    // The folder is its owner's alone: the holder's socket is in it.
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(organization, fs::Permissions::from_mode(0o700))
        .map_err(|err| format!("{}: {err}", organization.display()))?;
    Ok(files.len())
}

/// Removes the folders sealing left empty.
fn remove_empty(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            remove_empty(&entry.path());
            let _ = fs::remove_dir(entry.path());
        }
    }
}

/// Writes the sealed file whole: beside it, then moved into place.
fn keep(organization: &Path, sealed: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let path = organization.join(SEALED);
    let partial = organization.join(format!("{SEALED}.partial"));
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&partial)
        .and_then(|mut file| file.write_all(sealed))
        .and_then(|()| fs::rename(&partial, &path))
        .map_err(|err| format!("{}: {err}", path.display()))
}

/// The file key of `organization`'s sealed file, by `phrase`, from
/// whichever slot it opens.
pub fn open_with_phrase(organization: &Path, phrase: &str) -> Result<FileKey, String> {
    let path = organization.join(SEALED);
    let sealed = fs::read(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    seal::slots(&sealed)?
        .iter()
        .find_map(|slot| FileKey::from_phrase(slot, phrase))
        .ok_or_else(|| "that doesn't open it".to_owned())
}

/// Holds `organization` open with `key`, serving its files on its socket
/// until it's locked, idle `idle`, or `alive` says what it was opened for
/// is gone. Each write seals the whole again.
/// `ready` is called once it's listening.
pub fn hold(
    organization: &Path,
    key: FileKey,
    idle: Duration,
    alive: impl Fn() -> bool,
    ready: impl FnOnce(),
) -> Result<(), String> {
    let path = organization.join(SEALED);
    let bytes = fs::read(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    let mut slots = seal::slots(&bytes)?;
    let mut files = seal::open(&key, &bytes)?;
    let socket = socket(organization).map_err(|err| err.to_string())?;
    let _ = fs::remove_file(&socket);
    let listener =
        UnixListener::bind(&socket).map_err(|err| format!("{}: {err}", socket.display()))?;
    listener
        .set_nonblocking(true)
        .map_err(|err| err.to_string())?;
    ready();
    let mut last = Instant::now();
    let mut checked = Instant::now();
    let result = loop {
        if last.elapsed() > idle {
            break Ok(());
        }
        // What it was opened for gone, it closes: asked every few seconds.
        if checked.elapsed() > Duration::from_secs(5) {
            checked = Instant::now();
            if !alive() {
                break Ok(());
            }
        }
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            Err(err) => break Err(err.to_string()),
        };
        last = Instant::now();
        let _ = stream.set_nonblocking(false);
        match serve(stream, &mut files, &key, &mut slots, organization) {
            Ok(true) => break Ok(()),
            Ok(false) => {}
            // Its stderr is unlock's, gone once unlock is: a failed write
            // there mustn't stop it, as eprintln!'s panic would.
            Err(err) => {
                let _ = writeln!(io::stderr(), "holder: {err}");
            }
        }
    };
    let _ = fs::remove_file(&socket);
    result
}

/// `ok 0`, or the error.
fn reply(out: &mut UnixStream, done: Result<(), String>) -> io::Result<()> {
    match done {
        Ok(()) => writeln!(out, "ok 0"),
        Err(why) => writeln!(out, "error {why}"),
    }
}

fn unhex(hex: &str) -> Option<Vec<u8>> {
    hex.len()
        .is_multiple_of(2)
        .then(|| {
            (0..hex.len() / 2)
                .map(|at| u8::from_str_radix(hex.get(at * 2..at * 2 + 2)?, 16).ok())
                .collect()
        })
        .flatten()
}

/// The ways into `organization`, by label, from its holder.
pub fn ways(organization: &Path) -> io::Result<Vec<String>> {
    let bytes = ask(organization, "ways")?.unwrap_or_default();
    Ok(String::from_utf8_lossy(&bytes)
        .lines()
        .map(str::to_owned)
        .collect())
}

/// Adds the PIV card with `serial`, whose `slot` holds the key-agreement
/// key `card` (its public key), as a way in, through the open
/// organization's holder, which alone has the file's key.
pub fn enroll_piv(organization: &Path, serial: u32, slot: u8, card: &[u8]) -> io::Result<()> {
    let hex: String = card.iter().map(|byte| format!("{byte:02x}")).collect();
    ask(
        organization,
        &format!("enroll-piv {serial}:{slot:02x} {hex}"),
    )
    .map(drop)
}

/// Takes the way in called `label` away.
pub fn unenroll(organization: &Path, label: &str) -> io::Result<()> {
    ask(organization, &format!("unenroll {label}")).map(drop)
}

/// Answers one request; whether it asked to lock.
fn serve(
    stream: UnixStream,
    files: &mut Files,
    key: &FileKey,
    slots: &mut Vec<Slot>,
    organization: &Path,
) -> io::Result<bool> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut out = stream;
    let mut line = String::new();
    // A connection that asks nothing, as `unlocked`'s, is no error.
    if reader.read_line(&mut line)? == 0 {
        return Ok(false);
    }
    let words: Vec<&str> = line.trim_end().splitn(3, ' ').collect();
    match words.as_slice() {
        ["read", inside] => match files.get(*inside) {
            Some(bytes) => {
                writeln!(out, "ok {}", bytes.len())?;
                out.write_all(bytes)?;
            }
            None => writeln!(out, "none")?,
        },
        ["write", inside, length] => {
            let length: usize = length.parse().map_err(io::Error::other)?;
            let mut bytes = vec![0; length];
            reader.read_exact(&mut bytes)?;
            files.insert((*inside).to_owned(), bytes);
            match seal::seal(key, slots, files).and_then(|sealed| keep(organization, &sealed)) {
                Ok(()) => writeln!(out, "ok 0")?,
                Err(why) => writeln!(out, "error {why}")?,
            }
        }
        ["list", rest @ ..] => {
            let prefix = rest.first().copied().unwrap_or_default();
            let prefix = match prefix.is_empty() {
                true => String::new(),
                false => format!("{}/", prefix.trim_end_matches('/')),
            };
            let names: Vec<&str> = files
                .keys()
                .filter_map(|path| path.strip_prefix(&prefix))
                .filter_map(|rest| rest.split('/').next())
                .collect();
            let text = names.join("\n");
            writeln!(out, "ok {}", text.len())?;
            out.write_all(text.as_bytes())?;
        }
        ["remove", inside] => {
            let under = format!("{inside}/");
            files.retain(|path, _| path != inside && !path.starts_with(&under));
            match seal::seal(key, slots, files).and_then(|sealed| keep(organization, &sealed)) {
                Ok(()) => writeln!(out, "ok 0")?,
                Err(why) => writeln!(out, "error {why}")?,
            }
        }
        ["ways"] => {
            let labels: Vec<&str> = slots.iter().map(|slot| slot.label.as_str()).collect();
            let text = labels.join("\n");
            writeln!(out, "ok {}", text.len())?;
            out.write_all(text.as_bytes())?;
        }
        ["enroll-piv", at, card] => {
            let made = at
                .split_once(':')
                .and_then(|(serial, slot)| {
                    Some((
                        serial.parse::<u32>().ok()?,
                        u8::from_str_radix(slot, 16).ok()?,
                    ))
                })
                .ok_or_else(|| "a malformed serial or slot".to_owned())
                .and_then(|(serial, slot)| {
                    let card = unhex(card).ok_or("a malformed public key")?;
                    crate::piv::slot(key, serial, slot, &card)
                });
            match made {
                Ok(slot) if slots.iter().any(|kept| kept.label == slot.label) => {
                    writeln!(out, "error {} opens it already", slot.label)?
                }
                Ok(slot) => {
                    slots.push(slot);
                    reply(
                        &mut out,
                        seal::seal(key, slots, files)
                            .and_then(|sealed| keep(organization, &sealed)),
                    )?;
                }
                Err(why) => writeln!(out, "error {why}")?,
            }
        }
        ["unenroll", label @ ..] => {
            let label = label.join(" ");
            let before = slots.len();
            let left: Vec<Slot> = slots
                .iter()
                .filter(|slot| slot.label != label)
                .cloned()
                .collect();
            if left.len() == before {
                writeln!(out, "error no way in is called {label}")?;
            } else if left.is_empty() {
                writeln!(
                    out,
                    "error {label} is the only way in left: enroll another first"
                )?;
            } else {
                *slots = left;
                reply(
                    &mut out,
                    seal::seal(key, slots, files).and_then(|sealed| keep(organization, &sealed)),
                )?;
            }
        }
        ["lock"] => {
            writeln!(out, "ok 0")?;
            return Ok(true);
        }
        _ => writeln!(out, "error not a request")?,
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unlock_hint_names_the_project_or_the_organization() {
        assert!(unlock_command(Path::new("/home/a/.x/project")).ends_with(" unlock --project"));
        assert!(
            unlock_command(Path::new("/elsewhere/env/dev/project")).ends_with(" unlock --project")
        );
        assert!(
            unlock_command(Path::new("/home/a/.x/organizations/haelan"))
                .ends_with(" unlock --organization haelan")
        );
    }

    #[test]
    fn a_long_home_still_has_a_short_private_socket() {
        let organization = std::env::temp_dir()
            .join(format!("long-home-{}", std::process::id()))
            .join("a-home-folder-long-enough-to-push-a-socket-past-what-macos-takes");
        fs::create_dir_all(&organization).unwrap();
        let path = socket(&organization).unwrap();
        assert!(path.as_os_str().len() < 104);
        assert!(path.starts_with("/tmp"));
        let listener = UnixListener::bind(&path).unwrap();
        drop(listener);
        let _ = fs::remove_file(&path);
        // The same folder, the same socket.
        assert_eq!(socket(&organization).unwrap(), path);
        fs::remove_dir_all(organization.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_sealed_folder_reads_and_writes_through_its_holder() {
        let organization =
            std::env::temp_dir().join(format!("organization-{}", std::process::id()));
        let _ = fs::remove_dir_all(&organization);
        for (path, text) in [
            ("admin.pki", "credentials"),
            ("private/db.key", "a key"),
            ("public/db.crt", "a certificate"),
        ] {
            write(&organization.join(path), text.as_bytes(), true).unwrap();
        }
        let key = FileKey::new().unwrap();
        let slot = key.phrase_slot("passphrase", "open sesame").unwrap();
        assert_eq!(seal_folder(&organization, &key, &[slot]).unwrap(), 2);

        // Sealed: the private files are gone from the folder, the public stay.
        assert!(!organization.join("private").exists());
        assert!(organization.join("public/db.crt").exists());
        assert!(read(&organization.join("admin.pki")).is_err());

        let key = open_with_phrase(&organization, "open sesame").unwrap();
        let (ready, readied) = std::sync::mpsc::channel();
        let held = organization.clone();
        let holder = std::thread::spawn(move || {
            hold(
                &held,
                key,
                Duration::from_secs(60),
                || true,
                || ready.send(()).unwrap(),
            )
        });
        readied.recv().unwrap();
        // Asked whether it's there, as unlock asks, it keeps serving.
        assert!(unlocked(&organization));
        assert!(unlocked(&organization));
        assert_eq!(
            read_to_string(&organization.join("private/db.key")).unwrap(),
            "a key"
        );
        write(&organization.join("secrets/phrase"), b"ABCD", true).unwrap();
        assert_eq!(read(&organization.join("secrets/phrase")).unwrap(), b"ABCD");
        assert_eq!(
            read_to_string(&organization.join("public/db.crt")).unwrap(),
            "a certificate"
        );
        assert!(!organization.join("secrets").exists());
        lock(&organization).unwrap();
        holder.join().unwrap().unwrap();
        assert!(!unlocked(&organization));

        // What was written while open was sealed with the rest.
        let key = open_with_phrase(&organization, "open sesame").unwrap();
        let files = seal::open(&key, &fs::read(organization.join(SEALED)).unwrap()).unwrap();
        assert_eq!(files["secrets/phrase"], b"ABCD");
        fs::remove_dir_all(&organization).unwrap();
    }
}
