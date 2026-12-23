// SPDX-License-Identifier: MPL-2.0

//! PID 1.
//!
//! Mounts the kernel's virtual filesystems and starts its programs. It keeps
//! them running, starting each again when it ends, and reaps every child it
//! is handed, including orphans the kernel reparents to PID 1. Asked to
//! shut down, with SIGTERM, or to reboot, with SIGINT, as Ctrl-Alt-Del
//! asks PID 1, it stops every process, syncs, unmounts, and powers off or
//! restarts.
//!
//! It says how each program is doing in a small file of its own under
//! `/run/node/run/init/`, named after the program, such as `network`:
//!
//! ```text
//! program: /bin/plugins/network
//! state: running
//! pid: 42
//! restarts: 2
//! exit: signal SIGKILL
//! cgroup: /sys/fs/cgroup/network
//! memory-max: max
//! cpu-max: max 100000
//! ```
//!
//! `state` is `running` or `restarting`, `restarts` counts its starts after
//! the first, and `exit` is how it last ended; `cgroup` is the group it
//! runs in, and `memory-max` and `cpu-max` the limits the kernel holds that
//! group to, as its `memory.max` and `cpu.max` say; a program an extension
//! carries also has `extension=<name>`. The `node` plugin
//! publishes them to the store; init itself never talks to the store, so
//! nothing it depends on can stop it.
//!
//! Before starting any program, init checks every declaration against
//! the program inventory on its read-only root. Once disk keys are
//! locked, `supervision::launched` starts the approved programs whose extensions
//! have mounted. A file on an extension cannot grant permission to run.
//!
//! It is built on Rust's std. The syscalls std does not offer, such as
//! mount, power-off and waiting for any child, go through the `syscall` crate.

/// Prints a line of init's own to the console, and keeps it in init's log.
macro_rules! say {
    ($($arg:tt)*) => {
        $crate::logging::say(&format!($($arg)*))
    };
}

mod access;
mod admission;
mod clock;
mod groups;
mod logging;
mod modules;
mod mounts;
mod program;
mod shutdown;
mod supervision;

use std::panic;
use syscall::signal::{self, SignalSet};

fn main() {
    // Started again by init as its module loader: only that.
    let args: Vec<String> = std::env::args().collect();
    if std::process::id() != 1 && args.get(1).map(String::as_str) == Some(modules::LOADER) {
        modules::loader(&args[2..]);
    }
    // PID 1 must never exit: the kernel panics if it does. A panic in init
    // powers the machine off instead.
    panic::set_hook(Box::new(|info| {
        // On the console whatever is drawn there: it's the last word.
        println!("init: {info}");
        say!("init: {info}");
        shutdown::power_off()
    }));

    // Signals stay pending until init takes them with signal::wait, so none
    // interrupts init halfway through anything. PID 1 also gets no signal it
    // has not blocked or handled.
    signal::block(SignalSet::ALL);

    // 1. Establish the environment in which we can verify programs.
    mounts::mount_all();
    clock::floor_clock();
    logging::keep_kernel_messages();
    mounts::show_mounts();

    // 2. Start measurement before preparing any program to run.
    admission::measure();
    access::prepare();
    groups::enable_controllers();
    let declared = admission::declarations();

    // 3. Start only the programs eligible at this stage. The supervisor
    //    keeps the full inventory for programs that have to wait.
    let mut programs = program::initial(&declared);
    let mut watchdog = supervision::arm_watchdog();
    let end = supervision::supervise(&mut programs, &declared, watchdog.as_mut());

    // 4. Let the later programs record their last changes while the
    //    services that keep their history are still available.
    shutdown::finish(&programs, end, watchdog)
}
