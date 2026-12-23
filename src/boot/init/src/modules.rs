// SPDX-License-Identifier: MPL-2.0

//! Load drivers in a child process so that a stuck kernel module cannot strand PID 1.

use std::path::Path;
use syscall::identity::{Capability, Identity, users};
use syscall::process;

/// The list of kernel modules an image carries, in the order to load them,
/// one path a line. Only an image with a driver set has one (its board's
/// `modules=`, such as the Jetson's GPU driver and what it stands on), each
/// signed with its kernel build's key.
const MODULES: &str = "/lib/modules/order";

/// Where init says how each module's loading went, one line each:
/// `<path> loaded`, or `<path> failed <why>`, for the kernel plugin to
/// publish.
const MODULE_STATUS: &str = plugin::status::MODULES;

/// How long one module may take to load before init gives up on the
/// loader and boots on without the rest.
const MODULE_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The argument init gives itself to be the module loader.
pub(super) const LOADER: &str = "load-modules";

/// Loads the modules `MODULES` lists, once the disk keys are locked and
/// before the programs after the lock start, so the devices they make are
/// there for those programs, and the GPU's power-up doesn't overlap the
/// fTPM's work before the lock. A child does it, init
/// started again as the loader (`LOADER`), as its own user with only
/// `SYS_MODULE`: a driver that crashes inside `finit_module` takes the
/// loader down, never init. Then that module is marked failed and the
/// loader starts again with the ones after it. One that fails is said and
/// passed over: the node boots without what it drives.
pub(super) fn load_modules() -> bool {
    use std::io::BufRead;
    let Ok(order) = std::fs::read_to_string(MODULES) else {
        return false;
    };
    let mut left: Vec<String> = order
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    let mut status: Vec<plugin::status::Module> = Vec::new();
    let failed = |file: &str, reason: String| plugin::status::Module {
        file: file.to_owned(),
        loaded: false,
        reason,
    };
    let identity = Identity {
        user: users::MODULES,
        group: users::MODULES,
        groups: Vec::new(),
        capabilities: vec![Capability::SYS_MODULE],
        writable: None,
        sandbox: None,
        bind: None,
        reach: Vec::new(),
        signals: true,
        cgroup: None,
    };
    while !left.is_empty() {
        let mut command = std::process::Command::new("/proc/self/exe");
        command
            .arg(LOADER)
            .args(&left)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let mut child = match process::spawn_as(&mut command, &identity) {
            Ok(child) => child,
            Err(err) => {
                say!("init: starting the module loader failed: {err}");
                for path in &left {
                    status.push(failed(path, format!("the loader didn't start: {err}")));
                }
                break;
            }
        };
        // Its lines: `loading <path>`, then `loaded <path>` or
        // `failed <path> <why>`, read on a thread, so a module that never
        // finishes loading, its driver stuck in the kernel, holds init up
        // no longer than `MODULE_WAIT`.
        let (lines, heard) = std::sync::mpsc::channel();
        if let Some(out) = child.stdout.take() {
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                    if lines.send(line).is_err() {
                        return;
                    }
                }
            });
        }
        let mut done: Vec<String> = Vec::new();
        let mut loading = None;
        let stuck = loop {
            match heard.recv_timeout(MODULE_WAIT) {
                Ok(line) => {
                    if let Some(path) = line.strip_prefix("loading ") {
                        loading = Some(path.to_owned());
                    } else if let Some(path) = line.strip_prefix("loaded ") {
                        say!("init: loaded {path}");
                        status.push(plugin::status::Module {
                            file: path.to_owned(),
                            loaded: true,
                            reason: String::new(),
                        });
                        done.push(path.to_owned());
                        loading = None;
                    } else if let Some(rest) = line.strip_prefix("failed ") {
                        let (path, why) = rest.split_once(' ').unwrap_or((rest, ""));
                        say!("init: loading {path} failed: {why}");
                        status.push(failed(path, why.to_owned()));
                        done.push(path.to_owned());
                        loading = None;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break false,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break true,
            }
        };
        if stuck {
            // It may never come back from the kernel: init leaves it, and
            // its supervising reaps it if it ever ends.
            let _ = child.kill();
            let path = loading.unwrap_or_default();
            say!("init: loading {path} didn't finish in {MODULE_WAIT:?}: the rest are passed over");
            for path in left.iter().filter(|p| !done.contains(p)) {
                status.push(failed(path, "loading didn't finish".to_owned()));
            }
            break;
        }
        // That child alone: programs running by now are reaped by the
        // supervising loop, never here.
        let exited = match child.wait() {
            Ok(status) => status.to_string(),
            Err(err) => format!("waiting failed: {err}"),
        };
        match loading {
            // It died loading one: that driver crashed. The rest go on.
            Some(path) => {
                say!("init: loading {path} took the loader down ({exited}): passed over");
                status.push(failed(&path, format!("it crashed as it loaded ({exited})")));
                done.push(path);
            }
            None if done.len() < left.len() => {
                say!("init: the module loader stopped ({exited}) before the rest");
                for path in left.iter().filter(|path| !done.contains(path)) {
                    status.push(failed(path, format!("the loader stopped ({exited})")));
                }
                break;
            }
            None => {}
        }
        left.retain(|path| !done.contains(path));
    }
    let _ = std::fs::create_dir_all("/run/node/run");
    let loaded = status.iter().any(|module| module.loaded);
    if let Err(err) = std::fs::write(MODULE_STATUS, plugin::status::encode_modules(&status)) {
        say!("init: writing {MODULE_STATUS} failed: {err}");
    }
    loaded
}

/// The module loader: loads each module in `paths`, in order, saying
/// before each that it's loading it and after how it went, for init to
/// read. Init runs it as a child (`load_modules`).
pub(super) fn loader(paths: &[String]) -> ! {
    use std::io::Write;
    let mut out = std::io::stdout();
    for path in paths {
        let _ = writeln!(out, "loading {path}");
        let _ = out.flush();
        match syscall::module::load(Path::new(path)) {
            Ok(()) => {
                let _ = writeln!(out, "loaded {path}");
            }
            Err(err) => {
                let _ = writeln!(out, "failed {path} {err}");
            }
        }
        let _ = out.flush();
    }
    std::process::exit(0)
}
