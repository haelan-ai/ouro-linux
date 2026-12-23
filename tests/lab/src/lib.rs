// SPDX-License-Identifier: MPL-2.0

//! The test bench: what no person does, and every test of a node needs.
//! QEMU machines with their UEFI firmware, TPM (swtpm's), data disk and
//! monitor (`machine`), booted and watched (`boot_machine` and its forms,
//! `nodes`), copied (`clone_node`), the firmware built (`firmware`), and a
//! node's records waited on over its API (`over_apid`, `ready_over_apid`,
//! `until`, `wait_until`, `condition_of`, `newest_mark`, and the readers
//! `has`, `value` and `holds`).
//!
//! A person's steps are not here: making keys, building and stamping a
//! release, packing an extension, installing a node, upgrading one. Those
//! go through the built cli. The bench takes what it needs of them as
//! arguments: the firmware's code, the credentials' files.

pub mod firmware;
pub mod machine;
mod variables;

use std::{
    fs,
    io::{BufRead, BufReader},
    net::TcpListener,
    path::{Path, PathBuf},
    process::Stdio,
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

pub type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

thread_local! {
    /// What a machine's console lines are led by, such as a scenario's
    /// name, when several run side by side; none when empty.
    pub static LABEL: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
}

/// Boots `disk` through the firmware's `code` until the machine restarts
/// or powers off, giving it `timeout` to restart, printing its console and
/// calling `on_line` with each line and apid's port, and returns the
/// console. Its firmware variables are beside the disk already.
pub fn boot_machine_within(
    disk: &Path,
    code: &Path,
    timeout: Duration,
    on_line: impl FnMut(&str, u16) -> Result,
) -> Result<Vec<String>> {
    boot_machine_with(disk, code, timeout, true, on_line)
}

/// As `boot_machine_within`, but through the machine's restarts, as a
/// machine runs, until it powers off; apid stays at the one port.
pub fn boot_machine_through(
    disk: &Path,
    code: &Path,
    timeout: Duration,
    on_line: impl FnMut(&str, u16) -> Result,
) -> Result<Vec<String>> {
    boot_machine_with(disk, code, timeout, false, on_line)
}

/// Boots `disk` through the firmware's `code`, giving it `timeout`, until
/// it powers off, or restarts if `once`.
pub fn boot_machine_with(
    disk: &Path,
    code: &Path,
    timeout: Duration,
    once: bool,
    mut on_line: impl FnMut(&str, u16) -> Result,
) -> Result<Vec<String>> {
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let mut qemu = machine::qemu(disk, code, port)?;
    // QEMU exits when the machine asks to restart, instead of starting it
    // again.
    if once {
        qemu.arg("-no-reboot");
    }
    qemu.stdin(Stdio::null()).stdout(Stdio::piped());
    let mut child = qemu
        .spawn()
        .map_err(|err| format!("qemu-system-aarch64: {err}"))?;

    let stdout = child.stdout.take().expect("stdout is piped");
    let (lines, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if lines.send(line).is_err() {
                break;
            }
        }
    });

    let deadline = Instant::now() + timeout;
    let mut console = Vec::new();
    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(line) => {
                let line = line?.trim_end_matches('\r').to_owned();
                match LABEL.get() {
                    "" => println!("{line}"),
                    label => println!("[{label}] {line}"),
                }
                // A failed step ends the machine too, so none is left running.
                if let Err(err) = on_line(&line, port) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(err);
                }
                console.push(line);
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                child.kill()?;
                return Err(
                    format!("the machine did not restart within {}s", timeout.as_secs()).into(),
                );
            }
        }
    }
    let status = child.wait()?;
    if !status.success() {
        return Err(format!("QEMU exited with {status}").into());
    }
    Ok(console)
}

/// Where QEMU's monitor listens for the machine booting from `disk`.
pub fn monitor(disk: &Path) -> PathBuf {
    machine::monitor(disk)
}

/// A copy of the node at `disk`, `<name>-disk.img` beside it: its disk,
/// firmware variables, data disk and TPM, as a cloned VM has them.
pub fn clone_node(disk: &Path, name: &str) -> Result<PathBuf> {
    let copy = disk.with_file_name(format!("{name}-disk.img"));
    for extension in ["img", "vars", "nvme"] {
        let to = copy.with_extension(extension);
        let _ = fs::remove_file(&to);
        fs::copy(disk.with_extension(extension), &to)?;
    }
    let _ = fs::remove_file(monitor(&copy));
    let tpm = copy.with_extension("tpm");
    let _ = fs::remove_dir_all(&tpm);
    fs::create_dir_all(&tpm)?;
    for entry in fs::read_dir(disk.with_extension("tpm"))? {
        let entry = entry?;
        // The state, not a socket a swtpm left.
        if entry.file_type()?.is_file() {
            fs::copy(entry.path(), tpm.join(entry.file_name()))?;
        }
    }
    Ok(copy)
}

/// An empty virtual disk of `size` bytes at `path`, for a node to be
/// installed on.
pub fn empty_disk(path: &Path, size: u64) -> Result {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::File::create(path)?.set_len(size)?;
    Ok(())
}

/// Boots each of `disks`, by name, side by side, through the firmware's
/// `code`, each given `timeout`, and runs `checks` with each one's api
/// port on the host once all have started; `checks` powers them off.
pub fn nodes(
    disks: &[(&'static str, &Path)],
    code: &Path,
    timeout: Duration,
    checks: impl FnOnce(
        &std::collections::BTreeMap<&'static str, u16>,
    ) -> std::result::Result<(), String>,
) -> Result {
    // The segments they share, switched for as long as they run.
    let paths: Vec<&Path> = disks.iter().map(|&(_, disk)| disk).collect();
    let _hubs = machine::segment::hubs(&paths)?;
    let (ports, heard) = mpsc::channel();
    let (checked, ended) = thread::scope(|scope| {
        let machines: Vec<_> = disks
            .iter()
            .map(|&(name, disk)| {
                let ports = ports.clone();
                scope.spawn(move || {
                    let mut told = false;
                    boot_machine_with(disk, code, timeout, false, |_, port| {
                        if !told {
                            told = true;
                            let _ = ports.send((name, port));
                        }
                        Ok(())
                    })
                    .map(drop)
                    .map_err(|err| format!("node {name}: {err}"))
                })
            })
            .collect();
        let checked = (|| {
            let mut port = std::collections::BTreeMap::new();
            while port.len() < disks.len() {
                let (name, at) = heard
                    .recv_timeout(Duration::from_secs(120))
                    .map_err(|_| "a node never started".to_owned())?;
                port.insert(name, at);
            }
            checks(&port)
        })();
        let ended: Vec<std::result::Result<(), String>> = machines
            .into_iter()
            .map(|machine| {
                machine
                    .join()
                    .unwrap_or_else(|_| Err("a node's thread panicked".to_owned()))
            })
            .collect();
        (checked, ended)
    });
    checked?;
    for end in ended {
        end?;
    }
    Ok(())
}

/// The credentials in the file at `path`, as cli writes them.
fn credentials(path: &Path) -> std::io::Result<pki::Credentials> {
    let text = fs::read(path)?;
    pki::Credentials::decode(&text)
        .ok_or_else(|| std::io::Error::other(format!("{} holds no credentials", path.display())))
}

/// A client of the machine's apid, forwarded to `port` on the host, as the
/// holder of the credentials in `credentials`, signing its applies as the
/// signer in `signer`, if one, whose calls each wait at most `timeout`.
pub fn over_apid(
    port: u16,
    credentials: &Path,
    signer: Option<&Path>,
    timeout: Option<Duration>,
) -> std::io::Result<store::client::Client> {
    let held = self::credentials(credentials)?;
    let mut client =
        store::client::Client::connect_tls(&format!("127.0.0.1:{port}"), &held, timeout)?;
    if let Some(signer) = signer {
        signing(&mut client, signer)?;
    }
    Ok(client)
}

/// Has `client` sign its applies as the signer in the file at `signer`, as
/// a person's cli signs them.
pub fn signing(client: &mut store::client::Client, signer: &Path) -> std::io::Result<()> {
    client
        .sign_as(&credentials(signer)?)
        .map_err(|err| std::io::Error::other(err.to_string()))
}

/// Waits, over the API at `port`, as the holder of `credentials`, up to
/// `timeout`, for `node/ready`; or says what the conditions were when it
/// gave up.
pub fn ready_over_apid(
    port: u16,
    credentials: &Path,
    timeout: Duration,
) -> std::result::Result<(), String> {
    let deadline = Instant::now() + timeout;
    let mut last = String::from("the API never answered");
    while Instant::now() < deadline {
        match over_apid(port, credentials, None, Some(Duration::from_secs(5)))
            .map_err(|err| err.to_string())
            .and_then(|mut client| client.conditions(None).map_err(|err| err.to_string()))
        {
            Ok(conditions) => {
                if conditions
                    .iter()
                    .any(|c| c.namespace == "node" && c.name == "ready" && c.status)
                {
                    return Ok(());
                }
                last = conditions
                    .iter()
                    .filter(|c| !c.status)
                    .map(|c| format!("{}/{}: {}", c.namespace, c.name, c.reason))
                    .collect::<Vec<_>>()
                    .join("; ");
            }
            Err(err) => last = err,
        }
        thread::sleep(Duration::from_secs(2));
    }
    Err(format!("the node never came to node/ready: {last}"))
}

/// Waits up to `timeout` for `done` to say so, asking every two seconds;
/// fails, naming `what`, if it doesn't.
pub fn wait_until(
    what: &str,
    timeout: Duration,
    mut done: impl FnMut() -> std::result::Result<bool, String>,
) -> std::result::Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        if done()? {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!("waited {}s for {what}", timeout.as_secs()));
        }
        thread::sleep(Duration::from_secs(2));
    }
}

/// Waits, looking every second, until `test` holds, reaching apid again
/// through `connect` if it dropped; fails, saying `what`, if it doesn't
/// within `limit` seconds.
pub fn until(
    client: &mut store::client::Client,
    connect: &dyn Fn() -> std::result::Result<store::client::Client, String>,
    limit: u64,
    what: &str,
    mut test: impl FnMut(&mut store::client::Client) -> std::result::Result<bool, String>,
) -> std::result::Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(limit);
    while Instant::now() < deadline {
        match test(client) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(_) => *client = connect()?,
        }
        thread::sleep(Duration::from_secs(1));
    }
    Err(format!("{what}: not within {limit}s"))
}

/// Whether `namespace/name` holds, as the node says; none if unset.
pub fn condition_of(
    client: &mut store::client::Client,
    namespace: &str,
    name: &str,
) -> std::result::Result<Option<bool>, String> {
    Ok(client
        .conditions(Some(namespace))
        .map_err(|err| err.to_string())?
        .into_iter()
        .find(|c| c.name == name)
        .map(|c| c.status))
}

/// The newest known-good mark the history shows: a change with an
/// `observed=` line, not set aside.
pub fn newest_mark(client: &mut store::client::Client) -> std::result::Result<Option<u64>, String> {
    Ok(waits_records(client, "history", "history.Change.v1.state")?
        .into_iter()
        .filter(|(_, spec)| value(spec, "observed").is_some() && !has(spec, "set-aside", "yes"))
        .filter_map(|(id, _)| id.parse::<u64>().ok())
        .max())
}

/// Each record's spec of `namespace`'s `type`, with its ID.
pub fn waits_records(
    client: &mut store::client::Client,
    namespace: &str,
    r#type: &str,
) -> std::result::Result<Vec<(String, String)>, String> {
    client
        .list(&store::Collection::new(namespace, r#type))
        .map(|records| {
            records
                .into_iter()
                .map(|r| (r.key.id, String::from_utf8_lossy(&r.spec).into_owned()))
                .collect()
        })
        .map_err(|err| format!("listing {type}: {err}"))
}

/// Whether `text`, a record's spec, holds `field` with `value`: its
/// fields as the store reads them, up to its first section.
pub fn has(text: impl AsRef<str>, field: &str, value: &str) -> bool {
    store::Read::of(text.as_ref().as_bytes())
        .all(field)
        .any(|held| held == value)
}

/// The first value of `name` in `text`, a record's spec, as the store
/// reads its fields.
pub fn value(text: impl AsRef<str>, name: &str) -> Option<String> {
    store::Read::of(text.as_ref().as_bytes())
        .get(name)
        .map(str::to_owned)
}

/// Whether `text`, a record's spec, holds `line`, a `name=value`: the
/// value, or one of a list's items, of that name.
pub fn holds(text: impl AsRef<str>, line: &str) -> bool {
    line.split_once('=')
        .is_some_and(|(name, held)| has(text, name, held))
}
