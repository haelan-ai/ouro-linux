// SPDX-License-Identifier: MPL-2.0

//! Drain later programs while the services they need can still record the end of this boot.

use crate::mounts;
use crate::program::{Program, STATUS};
use crate::supervision::End;
use crate::supervision::reap;
use std::path::Path;
use std::time::{Duration, Instant};
use syscall::Errno;
use syscall::fs;
use syscall::process;
use syscall::process::Pid;
use syscall::signal;
use syscall::signal::{Signal, SignalSet};
use syscall::watchdog::Watchdog;

/// How long processes get to end after SIGTERM before init sends SIGKILL.
const GRACE: Duration = Duration::from_secs(1);
/// How long the programs started after the lock get to end after SIGTERM,
/// before init sends them SIGKILL, while those started early, the store
/// and trust among them, still run: for the history to record what the
/// node keeps across a reboot and anchor its orderly end. One that ends
/// sooner, as most do at once, is waited for no longer.
const DRAIN: Duration = Duration::from_secs(10);

/// Publish the intent to stop before signaling other processes.
pub(super) fn finish(programs: &[Program], end: End, mut watchdog: Option<Watchdog>) -> ! {
    let phase = match end {
        End::PowerOff => "shutting-down",
        End::Reboot => "rebooting",
    };
    let status = Path::new(STATUS);
    let said = std::fs::write(
        status.join(".init"),
        plugin::status::encode(&[
            ("program", "/init".to_owned()),
            ("state", "stopping".to_owned()),
            ("phase", phase.to_owned()),
            ("pid", "1".to_owned()),
        ]),
    )
    .and_then(|()| std::fs::rename(status.join(".init"), status.join("init")));
    if let Err(err) = said {
        say!("init: writing its own status failed: {err}");
    }
    // The programs started after the lock first, the history's among them,
    // which records what the node keeps and anchors its orderly end on its
    // stop signal, while the store and trust it needs still run.
    stop_after_lock(programs, watchdog.as_mut());

    // The TEE's supplicant stays to the end: on a board whose fTPM keeps
    // its state through it, the kernel's own shutdown tells the TPM to save
    // that state, which waits on the supplicant forever if it's gone.
    let supplicant = programs
        .iter()
        .find(|program| program.name() == "tee")
        .and_then(|program| program.pid);
    stop_all(supplicant);
    shutdown(end, watchdog)
}

/// Stops the programs started after the lock: SIGTERM to each, then waits
/// until every one has ended, or for [`DRAIN`], and sends SIGKILL to any
/// left, each named. Those started early, and anything else, stop after.
/// The watchdog is petted as [`supervise`] pets it while they end: the
/// wait is init's own, not a hang.
fn stop_after_lock(programs: &[Program], mut watchdog: Option<&mut Watchdog>) {
    let mut left: Vec<(Pid, &str)> = programs
        .iter()
        .filter(|program| !program.early)
        .filter_map(|program| Some((program.pid?, program.name())))
        .collect();
    if left.is_empty() {
        return;
    }
    let started = Instant::now();
    say!(
        "init: sending SIGTERM to the programs started after the lock: {}",
        left.iter()
            .map(|(_, name)| *name)
            .collect::<Vec<_>>()
            .join(", ")
    );
    for (pid, _) in &left {
        let _ = signal::send(*pid, Signal::TERM);
    }
    let deadline = started + DRAIN;
    let interval = watchdog
        .as_ref()
        .map(|watchdog| Duration::from_secs(u64::from(watchdog.timeout)) / 3);
    let mut next_pet = started;
    'waiting: while !left.is_empty() {
        if let (Some(watchdog), Some(interval)) = (watchdog.as_deref_mut(), interval)
            && Instant::now() >= next_pet
        {
            if let Err(err) = watchdog.pet() {
                say!("init: petting the watchdog failed: {err}");
            }
            next_pet = Instant::now() + interval;
        }
        loop {
            match process::try_wait() {
                Ok(Some((pid, exit))) => {
                    say!("init: reaped {pid} ({exit})");
                    left.retain(|(stopping, _)| *stopping != pid);
                }
                Ok(None) => break,
                Err(Errno::INTR) => {}
                Err(_) => break 'waiting,
            }
        }
        let rest = deadline.saturating_duration_since(Instant::now());
        if left.is_empty() || rest.is_zero() {
            break;
        }
        let rest = match interval {
            Some(_) => rest.min(next_pet.saturating_duration_since(Instant::now())),
            None => rest,
        };
        let _ = signal::wait(SignalSet::NONE.with(Signal::CHLD), Some(rest));
    }
    let took = started.elapsed().as_millis();
    if left.is_empty() {
        say!("init: the programs started after the lock ended in {took} ms");
        return;
    }
    for (pid, name) in left {
        say!("init: {name} ({pid}) didn't end in {took} ms: sending SIGKILL");
        let _ = signal::send(pid, Signal::KILL);
    }
}

/// Stops every process but `spare`: SIGTERM first, then SIGKILL for
/// whatever is left after the grace period. Returns once all of them are
/// reaped. With nothing to spare, every process is signalled at once;
/// with one, each of the others by its PID.
fn stop_all(spare: Option<Pid>) {
    let Some(spare) = spare else {
        say!("init: sending SIGTERM to every process");
        if let Err(err) = signal::send_all(Signal::TERM) {
            say!("init: sending SIGTERM failed: {err}");
        }

        let deadline = Instant::now() + GRACE;
        while reap(&mut []) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            // Out of time: nothing ended during the rest of the grace period.
            if let Ok(None) = signal::wait(SignalSet::NONE.with(Signal::CHLD), Some(left)) {
                break;
            }
        }

        // Anything still running ignored SIGTERM. SIGKILL can't be ignored.
        if reap(&mut []) {
            say!("init: sending SIGKILL to every process");
            if let Err(err) = signal::send_all(Signal::KILL) {
                say!("init: sending SIGKILL failed: {err}");
            }
        }
        reap_all();
        return;
    };
    say!("init: sending SIGTERM to every process but the TEE's supplicant ({spare})");
    for signal in [Signal::TERM, Signal::KILL] {
        for pid in others(spare) {
            let _ = signal::send(pid, signal);
        }
        let deadline = Instant::now() + GRACE;
        loop {
            reap(&mut []);
            if others(spare).is_empty() {
                say!("init: every process but the TEE's supplicant has ended");
                return;
            }
            if Instant::now() >= deadline {
                break;
            }
            let _ = signal::wait(
                SignalSet::NONE.with(Signal::CHLD),
                Some(Duration::from_millis(50)),
            );
        }
        if signal == Signal::TERM {
            say!("init: sending SIGKILL to what's left but the TEE's supplicant");
        }
    }
    say!("init: some processes didn't end: shutting down anyway");
}

/// Every process but init, `spare` and the kernel's own threads, which have
/// no command line (nor do processes that ended, until they're reaped).
fn others(spare: Pid) -> Vec<Pid> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter(|&pid| pid != 1 && Pid::from(pid) != spare)
        .filter(|pid| {
            std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|line| !line.is_empty())
        })
        .map(Pid::from)
        .collect()
}

/// Waits for children until none are left.
fn reap_all() {
    loop {
        match process::wait() {
            Ok((pid, exit)) => say!("init: reaped {pid} ({exit})"),
            Err(Errno::INTR) => {}
            Err(Errno::CHILD) => break,
            Err(err) => {
                say!("init: waiting for children failed: {err}");
                break;
            }
        }
    }

    say!("init: no children left");
}

/// Flushes writes, unmounts in reverse order, and powers off or restarts.
fn shutdown(end: End, watchdog: Option<Watchdog>) -> ! {
    fs::sync();

    // The watchdog stays armed to the end: a hang in the kernel's own
    // shutdown, such as a device that never answers, still ends in a
    // restart. Held open, it keeps /dev busy, which is detached instead.
    let _armed = watchdog;

    // Everything mounted, last first: init's own mounts, and any a plugin
    // made inside them, such as the EFI partition under /run, which has to
    // go before /run can. The root stays.
    let mounted: Vec<String> = std::fs::read_to_string("/proc/mounts")
        .map(|mounts| {
            mounts
                .lines()
                .filter_map(|line| line.split(' ').nth(1).map(str::to_owned))
                .filter(|target| target != "/")
                .collect()
        })
        .unwrap_or_else(|_| mounts::targets());
    for target in mounted.iter().rev() {
        let Ok(path) = std::ffi::CString::new(target.as_str()) else {
            continue;
        };
        match fs::unmount(&path) {
            Ok(()) => say!("init: unmounted {target}"),
            // init's own journals, under /run, are open to the last line:
            // detached, the mount goes once they close.
            Err(err) if err.raw() == 16 => match fs::detach(&path) {
                Ok(()) => say!("init: unmounted {target}, detached: init's journals were open"),
                Err(err) => say!("init: unmounting {target} failed: {err}"),
            },
            Err(err) => say!("init: unmounting {target} failed: {err}"),
        }
    }

    match end {
        End::PowerOff => power_off(),
        End::Reboot => {
            let err = process::restart();
            say!("init: restarting failed: {err}");
            power_off()
        }
    }
}

/// PID 1 must never return: the kernel panics if it exits.
pub(super) fn power_off() -> ! {
    let err = process::power_off();
    say!("init: powering off failed: {err}");

    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}
