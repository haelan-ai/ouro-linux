// SPDX-License-Identifier: MPL-2.0

//! Release programs as their startup conditions hold, reap children and act on shutdown signals.

use crate::access::driver_devices;
use crate::access::give_devices;
use crate::admission::device_group;
use crate::modules::load_modules;
use crate::program::Program;
use plugin::Declaration;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use syscall::Errno;
use syscall::identity::Identity;
use syscall::process;
use syscall::process::Pid;
use syscall::signal;
use syscall::signal::{Signal, SignalSet};
use syscall::watchdog::Watchdog;

/// The hardware watchdog's device.
const WATCHDOG: &str = "/dev/watchdog";

/// Where the volume plugin mounts each extension, at `/extensions/<name>`.
const EXTENSIONS: &str = "/extensions";

/// What the volume plugin writes once it has tried to open the node's
/// partitions.
const DONE: &str = "/run/node/run/volumes/done";

/// How long the volume plugin gets to try them. Past it, init locks the
/// TPM anyway and starts the rest with the disks shut.
const OPEN_WAIT: Duration = Duration::from_secs(60);

/// Whether the driver set's devices have been given to their group, which
/// the programs in it wait for.
static DEVICES_GIVEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Arms the hardware watchdog, if the kernel command line asks for one with
/// `ouro.node.watchdog=<seconds>` and the machine has one. From then on init pets
/// it, so if init or the kernel hangs, the board restarts the machine.
pub(super) fn arm_watchdog() -> Option<Watchdog> {
    let cmdline = std::fs::read_to_string("/proc/cmdline").ok()?;
    let seconds: u32 = plugin::kernel::argument(&cmdline, "node.watchdog")?
        .parse()
        .ok()?;
    match Watchdog::arm(WATCHDOG, seconds) {
        Ok(watchdog) => {
            say!("init: armed the watchdog: {} s", watchdog.timeout);
            Some(watchdog)
        }
        Err(err) => {
            say!("init: arming the watchdog failed: {err}");
            None
        }
    }
}

/// How init ends, once asked to.
#[derive(Clone, Copy)]
pub(super) enum End {
    /// SIGTERM.
    PowerOff,
    /// SIGINT, as the kernel sends PID 1 for Ctrl-Alt-Del.
    Reboot,
}

/// Keeps the programs running until init is asked to shut down. Each turn
/// waits for a signal, or for the next restart to fall due.
pub(super) fn supervise(
    programs: &mut Vec<Program>,
    declared: &[(Declaration, Identity)],
    mut watchdog: Option<&mut Watchdog>,
) -> End {
    // Pet the watchdog three times a timeout, so one late turn doesn't
    // restart the machine.
    let interval = watchdog
        .as_ref()
        .map(|watchdog| Duration::from_secs(u64::from(watchdog.timeout)) / 3);
    let mut next_pet = Instant::now();
    let opening = Instant::now() + OPEN_WAIT;
    let mut locked = false;
    let mut refused = false;
    let mut started_after_lock = false;
    // The volume plugin's word wakes init the moment it's written: a
    // thread watches for it and signals init, so nothing polls.
    hear_volumes();
    loop {
        if !locked && (Path::new(DONE).exists() || Instant::now() >= opening) {
            locked = true;
            if !lock() {
                // A TPM that's there but whose lock didn't turn: nothing
                // after the lock starts, so nothing could ever ask for the
                // disk keys, and the watchdog, no longer petted, restarts
                // the machine to try again.
                refused = true;
            }
        }
        if locked && !refused && !started_after_lock {
            started_after_lock = true;
            // Kernel modules after the lock: less of the kernel runs while
            // the disk keys can still be unsealed, and nothing before the
            // lock needs one; the GPU's programs start after it.
            if load_modules() {
                // A driver can go on making its nodes after its module
                // returns. They're given to the set's group once the one
                // the set waits for appears, on a thread, so nothing else
                // waits on the driver; the programs in the set's group, as
                // the GPU's helper, start once they're given.
                // Programs in the set's group start once it's given them.
                let group = driver_devices().and_then(|devices| device_group(&devices.group));
                if let Some(group) = group {
                    for program in programs.iter_mut().filter(|p| p.after_lock) {
                        program.wait_for_devices(group);
                    }
                }
                std::thread::spawn(|| {
                    if let Some(ready) = driver_devices().and_then(|devices| devices.ready) {
                        let appeared =
                            syscall::inotify::until(c"/dev", Duration::from_secs(60), || {
                                Path::new(&ready).exists().then_some(())
                            });
                        if appeared.is_none() {
                            say!("init: {ready} didn't appear in 60 s");
                        }
                    }
                    give_devices();
                    DEVICES_GIVEN.store(true, std::sync::atomic::Ordering::SeqCst);
                    let _ = signal::send(Pid::INIT, Signal::USR1);
                });
            } else {
                give_devices();
                DEVICES_GIVEN.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            let mut launched = launched(declared);
            if let Some(group) = driver_devices().and_then(|devices| device_group(&devices.group)) {
                for program in &mut launched {
                    program.wait_for_devices(group);
                }
            }
            programs.extend(launched);
            for program in programs.iter_mut().filter(|p| p.after_lock) {
                program.after_lock = false;
                if !program.after_devices {
                    program.start();
                }
            }
        }
        // Those waiting for their driver's devices, once they're given.
        if DEVICES_GIVEN.load(std::sync::atomic::Ordering::SeqCst) {
            for program in programs.iter_mut().filter(|p| p.after_devices) {
                program.after_devices = false;
                program.start();
            }
        }

        // A boot whose lock didn't turn isn't kept alive: the watchdog
        // restarts it.
        if let (Some(watchdog), Some(interval)) = (watchdog.as_deref_mut(), interval)
            && Instant::now() >= next_pet
            && !refused
        {
            if let Err(err) = watchdog.pet() {
                say!("init: petting the watchdog failed: {err}");
            }
            next_pet = Instant::now() + interval;
        }

        let next = programs
            .iter()
            .filter_map(|p| p.restart_at)
            .chain(interval.map(|_| next_pet))
            // Until the lock, its backstop.
            .chain((!locked).then_some(opening))
            .min();
        let timeout = next.map(|at| at.saturating_duration_since(Instant::now()));

        match signal::wait(SignalSet::ALL, timeout) {
            Ok(None) => {}
            Ok(Some((Signal::CHLD, _))) => {
                reap(programs);
            }
            Ok(Some((Signal::TERM, from))) => {
                say!("init: SIGTERM from {from}, shutting down");
                return End::PowerOff;
            }
            Ok(Some((Signal::INT, from))) => {
                say!("init: SIGINT from {from}, rebooting");
                return End::Reboot;
            }
            // The volume plugin's word, from `hear_volumes`: looked at
            // above, as the loop goes round.
            Ok(Some((Signal::USR1, _))) => {}
            Ok(Some((sig, from))) => say!("init: ignoring {sig} from {from}"),
            Err(Errno::INTR) => {}
            Err(err) => say!("init: waiting for signals failed: {err}"),
        }

        let now = Instant::now();
        for program in programs.iter_mut() {
            program.restart_if_due(now);
        }
    }
}

/// Watches for the volume plugin's word (`DONE`) through inotify, and
/// sends init SIGUSR1 once it's there, so the lock comes the moment it is.
fn hear_volumes() {
    thread::spawn(|| {
        let Ok(dir) = std::ffi::CString::new("/run/node/run/volumes") else {
            return;
        };
        let Ok(mut watch) = syscall::inotify::Watch::new(
            &dir,
            syscall::inotify::CLOSE_WRITE | syscall::inotify::CREATE,
        ) else {
            say!(
                "init: watching for the volume plugin's word failed: the lock waits for its backstop"
            );
            return;
        };
        while !Path::new(DONE).exists() {
            if watch.wait().is_err() {
                return;
            }
        }
        let _ = signal::send(Pid::INIT, Signal::USR1);
    });
}

/// The plugins extensions carry that the image declares, once the volume
/// plugin has mounted their extensions, which it does only for one whose
/// root hash the image pins: each runs as its declaration says, its path
/// inside its extension. A program an extension brings that the image
/// doesn't declare (in an extension's own `plugins/`) is said,
/// and never runs: an extension says nothing about what may run.
fn launched(declared: &[(Declaration, Identity)]) -> Vec<Program> {
    let mounts = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mounted: Vec<&str> = mounts
        .lines()
        .filter_map(|mount| {
            // "<source> <target> <fstype> ...": the extensions, EROFS each.
            let mut fields = mount.split(' ');
            let (Some(target), Some("erofs")) = (fields.nth(1), fields.next()) else {
                return None;
            };
            target
                .strip_prefix(EXTENSIONS)
                .and_then(|rest| rest.strip_prefix('/'))
                .filter(|name| !name.is_empty() && !name.contains('/'))
        })
        .collect();
    for extension in &mounted {
        let target = format!("{EXTENSIONS}/{extension}");
        let brought: Vec<String> = std::fs::read_dir(format!("{target}/plugins"))
            .map(|dir| {
                dir.flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        for file in brought {
            let name = plugin::named(&file).unwrap_or(&file).to_owned();
            let declared_here = declared.iter().any(|(declaration, _)| {
                declaration.name == name && declaration.extension.as_deref() == Some(extension)
            });
            if !declared_here {
                say!(
                    "init: extension {extension} brings {name}, which the image doesn't declare; it doesn't start"
                );
            }
        }
    }
    // A program the image declares inside an extension that isn't mounted
    // doesn't start: said, never silently.
    for (declaration, _) in declared {
        if let Some(extension) = declaration.extension.as_deref()
            && !mounted.contains(&extension)
        {
            say!(
                "init: {} waits on extension {extension}, which isn't mounted; it doesn't start",
                declaration.name
            );
        }
    }
    declared
        .iter()
        .filter(|(declaration, _)| {
            declaration
                .extension
                .as_deref()
                .is_some_and(|extension| mounted.contains(&extension))
        })
        .map(|(declaration, identity)| Program::new(declaration, identity))
        .collect()
}

/// Locks the disk keys: extends `tpm::LOCK_PCR`, which they're sealed to at
/// zeros, so nothing can unseal them until the machine restarts.
fn lock() -> bool {
    if !Path::new(DONE).exists() {
        say!("init: the volume plugin didn't finish in time; locking the disk keys anyway");
    }
    // A machine with no TPM has no keys to lock. One whose TPM is there
    // but busy or failing is tried again, for 10 s, never taken for one
    // with none: a lock that silently didn't turn would leave the disk keys
    // to any program compromised later.
    if !Path::new(tpm::DEVICE).exists() {
        say!("init: there's no TPM, so no disk keys to lock");
        return true;
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let locked = tpm::Tpm::open()
            .map_err(|err| err.to_string())
            .and_then(|mut tpm| {
                tpm.extend(tpm::LOCK_PCR, &tpm::LOCKED)
                    .map_err(|err| err.to_string())
            });
        match locked {
            Ok(()) => {
                say!(
                    "init: locked the disk keys (PCR {}) until the next boot",
                    tpm::LOCK_PCR
                );
                return true;
            }
            Err(err) if Instant::now() >= deadline => {
                say!("init: LOCKING THE DISK KEYS FAILED: {err}; nothing more starts this boot");
                return false;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(500)),
        }
    }
}

/// Reaps every child that has ended, and schedules a restart for each of
/// `programs` among them. Returns whether any children are left.
///
/// Besides its own children, PID 1 inherits every process whose parent exits
/// first, and unless something waits for them their exit status stays
/// behind as a zombie. SIGCHLD does not count them: several children can
/// end behind one signal, so this reaps until none is waiting.
pub(super) fn reap(programs: &mut [Program]) -> bool {
    loop {
        match process::try_wait() {
            Ok(Some((pid, exit))) => {
                say!("init: reaped {pid} ({exit})");
                if let Some(program) = programs.iter_mut().find(|p| p.pid == Some(pid)) {
                    program.exited(exit);
                }
            }
            Ok(None) => return true,
            Err(Errno::INTR) => {}
            Err(Errno::CHILD) => return false,
            Err(err) => {
                say!("init: waiting for children failed: {err}");
                return true;
            }
        }
    }
}
