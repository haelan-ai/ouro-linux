// SPDX-License-Identifier: MPL-2.0

//! The tee program: OP-TEE's supplicant on a board that keeps its files
//! through Linux. init starts it before trust when the board's file says
//! `tee=ree`. It opens the kernel's supplicant device and the `tee`
//! partition, then answers OP-TEE's requests one at a time for as long
//! as the node runs. Once it has opened the device, the kernel lists the
//! trusted applications that wait for it, the fTPM among them, and the
//! TPM appears.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

use syscall::tee::{self as device, Device, Shared};
use tee::{
    ERROR_BAD_PARAMETERS, ERROR_NOT_SUPPORTED, ERROR_OUT_OF_MEMORY, ERROR_STORAGE_NO_SPACE, FS,
    Files, Memory, Param, Partition, SHM_ALLOC, SHM_FREE, SUCCESS,
};

/// The supplicant's device.
const DEVICE: &str = "/dev/teepriv0";

/// The partition's label.
const LABEL: &str = "tee";

/// How long to wait for the device and the partition to appear: OP-TEE's
/// driver and the NVMe disk may come up after init starts this.
const WAIT: Duration = Duration::from_secs(30);

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            println!("tee: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    // Where OP-TEE's files live, decided once, before OP-TEE is served: the
    // boot disk's `tee` partition, or memory when this boot has none (a
    // network boot, or a disk laid out without one). Never a partition
    // found later: the fTPM's state then would be a fresh one written over
    // the board's real one, and the disk keys sealed to it lost.
    let (mut partition, path, kept) = match storage()? {
        Some(path) => {
            let file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .map_err(|err| format!("opening {}: {err}", path.display()))?;
            let (partition, kept) = Partition::open(file)
                .map_err(|err| format!("reading {}: {err}", path.display()))?;
            println!("tee: {} files kept on {}", kept.len(), path.display());
            (Some(partition), path, kept)
        }
        None => {
            println!(
                "tee: this boot's disk has no tee partition: OP-TEE's files are kept in memory, and go at the next boot"
            );
            (None, PathBuf::new(), Default::default())
        }
    };
    let mut files = Files::new(kept);

    wait(DEVICE, || Path::new(DEVICE).exists().then_some(())).ok_or(format!(
        "{DEVICE} didn't appear: is OP-TEE in the device tree?"
    ))?;
    let tee = Device::open(Path::new(DEVICE)).map_err(|err| format!("opening {DEVICE}: {err}"))?;
    let version = tee.version().map_err(|err| format!("{DEVICE}: {err}"))?;
    if version.general & device::PRIVILEGED == 0 {
        return Err(format!("{DEVICE} isn't a supplicant's device"));
    }
    println!("tee: serving OP-TEE");

    let mut memory = Shm::default();
    loop {
        let mut request = tee
            .receive()
            .map_err(|err| format!("receiving a request: {err}"))?;
        let mut params: Vec<Param> = request
            .params()
            .iter()
            .map(|p| Param {
                kind: p.kind(),
                a: p.a,
                b: p.b,
                c: p.c,
            })
            .collect();

        let mut stop = None;
        let result = match request.func {
            SHM_ALLOC => match params.as_slice() {
                [p] => match tee.allocate(p.b as usize) {
                    Ok(shared) => {
                        params[0].c = shared.id as u64;
                        memory.0.insert(shared.id as u64, shared);
                        SUCCESS
                    }
                    Err(_) => ERROR_OUT_OF_MEMORY,
                },
                _ => ERROR_BAD_PARAMETERS,
            },
            SHM_FREE => match params.as_slice() {
                [p] => match memory.0.remove(&p.b) {
                    Some(_) => SUCCESS,
                    None => ERROR_BAD_PARAMETERS,
                },
                _ => ERROR_BAD_PARAMETERS,
            },
            FS => {
                let done = files.request(&mut params, &mut memory);
                if let (true, Some(partition)) = (done.changed, partition.as_mut()) {
                    match partition.save(&files.named()) {
                        Ok(true) => done.result,
                        Ok(false) => {
                            stop =
                                Some("OP-TEE's files no longer fit the tee partition".to_owned());
                            ERROR_STORAGE_NO_SPACE
                        }
                        Err(err) => {
                            stop = Some(format!("saving to {}: {err}", path.display()));
                            ERROR_STORAGE_NO_SPACE
                        }
                    }
                } else {
                    done.result
                }
            }
            _ => ERROR_NOT_SUPPORTED,
        };

        for (to, from) in request.params_mut().iter_mut().zip(&params) {
            to.a = from.a;
            to.b = from.b;
            to.c = from.c;
        }
        tee.answer(result, &request)
            .map_err(|err| format!("answering a request: {err}"))?;
        // What's in memory has moved past what's kept: start again from
        // the partition, as init will.
        if let Some(stop) = stop {
            return Err(stop);
        }
    }
}

/// Shared memory OP-TEE asked for, by ID.
#[derive(Default)]
struct Shm(BTreeMap<u64, Shared>);

impl Memory for Shm {
    fn read(&self, id: u64, offset: u64, len: u64) -> Option<Vec<u8>> {
        let bytes = self.0.get(&id)?.bytes();
        let start = usize::try_from(offset).ok()?;
        let end = start.checked_add(usize::try_from(len).ok()?)?;
        bytes.get(start..end).map(<[u8]>::to_vec)
    }

    fn write(&mut self, id: u64, offset: u64, data: &[u8]) -> bool {
        let Some(shared) = self.0.get_mut(&id) else {
            return false;
        };
        let Ok(start) = usize::try_from(offset) else {
            return false;
        };
        match shared.bytes_mut().get_mut(start..start + data.len()) {
            Some(range) => {
                range.copy_from_slice(data);
                true
            }
            None => false,
        }
    }
}

/// Where OP-TEE's files are kept: the boot disk's partition labeled `tee`,
/// or `None` for memory, when the stub recorded no boot partition (a
/// network boot) or the boot disk has no such partition. A boot disk the
/// kernel hasn't listed yet is waited for, woken by its node appearing in
/// `/dev`, never on a timer.
fn storage() -> Result<Option<PathBuf>, String> {
    // init finds the boot disk, by the stub's record and the disk's GPT,
    // which this program can't read, and says which, or `none`.
    let read = || {
        fs::read_to_string(disk::RESOLVED)
            .ok()
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    let boot = match read() {
        Some(boot) => boot,
        None => {
            println!("tee: waiting for init to say which disk this booted from");
            syscall::inotify::until(c"/run/node/run", WAIT, read)
                .ok_or("init never said which disk this booted from")?
        }
    };
    if boot == "none" {
        return Ok(None);
    }
    // A disk's partitions come with it, so it's there or it isn't.
    Ok(partition(&boot))
}

/// The partition labeled `tee` on the disk `boot`, as the kernel names
/// partitions in their uevents.
fn partition(boot: &str) -> Option<PathBuf> {
    for entry in fs::read_dir("/sys/class/block").ok()?.flatten() {
        let Ok(uevent) = fs::read_to_string(entry.path().join("uevent")) else {
            continue;
        };
        let field = |key: &str| {
            uevent
                .lines()
                .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
        };
        if field("PARTNAME") == Some(LABEL)
            && let Some(name) = field("DEVNAME")
            && disk::disk_of(Path::new(disk::BLOCK), name).as_deref() == Some(boot)
        {
            return Some(Path::new("/dev").join(name));
        }
    }
    None
}

/// Waits up to `WAIT` for `ready` to give something, saying once that
/// it's waiting.
fn wait<T>(what: &str, ready: impl Fn() -> Option<T>) -> Option<T> {
    if let Some(found) = ready() {
        return Some(found);
    }
    println!("tee: waiting for {what}");
    // Looked at again each time the kernel makes a node in /dev.
    syscall::inotify::until(c"/dev", WAIT, ready)
}
