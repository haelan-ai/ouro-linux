// SPDX-License-Identifier: MPL-2.0

//! Keep one admitted program and its restart history together. Starting it always uses the identity derived at boot.

use crate::logging::CONSOLE;
use crate::logging::capture;
use crate::logging::plain;
use journal::Stream;
use plugin::Declaration;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use syscall::identity::Identity;
use syscall::process;
use syscall::process::{Exit, Pid};

/// The wait before restarting a program that ended. It doubles each time
/// the program ends again soon after starting, up to `RESTART_DELAY_MAX`.
const RESTART_DELAY: Duration = Duration::from_millis(100);
const RESTART_DELAY_MAX: Duration = Duration::from_secs(5);

/// A program that ran at least this long before it ended is restarted
/// after the shortest wait again.
const STABLE: Duration = Duration::from_secs(10);

/// Where init says how each program is doing: on the tmpfs on `/run`, the
/// node's mirror of `/run`.
pub(super) const STATUS: &str = plugin::status::DIR;

/// A program init keeps running.
pub(super) struct Program {
    path: &'static str,
    /// The approved name shared by its identity, status file and log.
    name: &'static str,
    /// What it's started with.
    args: Vec<String>,
    /// The extension that carries the program, if any.
    extension: Option<&'static str>,
    /// Its process, while it runs.
    pub(super) pid: Option<Pid>,
    /// When it last started.
    started: Instant,
    /// When to start it again, once it has ended.
    pub(super) restart_at: Option<Instant>,
    /// The wait before the next restart.
    delay: Duration,
    /// How many times it has been started again.
    restarts: u32,
    /// How it last ended.
    exit: Option<Exit>,
    /// Its log, which every start's output goes to.
    log: &'static Mutex<journal::Writer>,
    /// Whether it waits for the disk keys to be locked before it starts.
    pub(super) after_lock: bool,
    /// Whether it starts before the lock, as its declaration says: those
    /// that don't are stopped first, while these run.
    pub(super) early: bool,
    /// Whether it waits for its driver's devices to be given to their
    /// group, which it's in, before it starts: started any sooner, it's
    /// refused them and restarts.
    pub(super) after_devices: bool,
    /// Who it runs as, from its declaration.
    identity: Identity,
}

/// Build the initial set from the approved inventory. The storage lock
/// still determines which members of this set can start immediately.
pub(super) fn initial(declared: &[(Declaration, Identity)]) -> Vec<Program> {
    let mut programs: Vec<Program> = declared
        .iter()
        // Those an extension carries start once it's mounted, after the lock.
        .filter(|(declaration, _)| declaration.extension.is_none())
        // With a plain console there's no screen to draw.
        .filter(|(declaration, _)| declaration.path != CONSOLE || !plain())
        .filter(|(declaration, _)| {
            let held = Path::new(&declaration.path).exists();
            if !held {
                say!("init: {} is not in this image", declaration.path);
            }
            held
        })
        .map(|(declaration, identity)| Program::new(declaration, identity))
        .collect();
    for program in programs.iter_mut().filter(|p| !p.after_lock) {
        program.start();
    }
    programs
}

impl Program {
    pub(super) fn wait_for_devices(&mut self, group: u32) {
        self.after_devices = self.identity.groups.contains(&group);
    }

    pub(super) fn restart_if_due(&mut self, now: Instant) {
        if self.restart_at.is_some_and(|at| at <= now) {
            self.restarts += 1;
            self.start();
        }
    }

    pub(super) fn exited(&mut self, exit: Exit) {
        self.exit = Some(exit);
        self.ended();
    }

    /// The program `declaration` declares, kept for good once made at
    /// boot, so its strings live as long as init.
    pub(super) fn new(declaration: &Declaration, identity: &Identity) -> Self {
        let leak = |text: &str| -> &'static str { Box::leak(text.to_owned().into_boxed_str()) };
        let name = leak(&declaration.name);
        Self {
            path: leak(&declaration.path),
            name,
            args: declaration.args.clone(),
            extension: declaration.extension.as_deref().map(leak),
            pid: None,
            started: Instant::now(),
            restart_at: None,
            delay: RESTART_DELAY,
            restarts: 0,
            exit: None,
            after_lock: !declaration.early,
            early: declaration.early,
            after_devices: false,
            identity: identity.clone(),
            log: Box::leak(Box::new(Mutex::new(journal::Writer::new(
                journal::DIR,
                name,
            )))),
        }
    }

    /// The name on its declaration in the boot image.
    pub(super) fn name(&self) -> &str {
        self.name
    }

    /// Writes the program's status file. Written beside it and renamed over
    /// it, so a reader never sees half of one. A failure is only reported:
    /// it never stops init.
    fn write_status(&self) {
        let mut fields = vec![("program", self.path.to_string())];
        if let Some(extension) = self.extension {
            fields.push(("extension", extension.to_string()));
        }
        match self.pid {
            Some(pid) => {
                fields.push(("state", "running".to_owned()));
                fields.push(("pid", pid.to_string()));
            }
            None => fields.push(("state", "restarting".to_owned())),
        }
        fields.push(("restarts", self.restarts.to_string()));
        if let Some(exit) = &self.exit {
            fields.push(("exit", exit.to_string()));
        }
        // Its cgroup, and the limits the kernel holds it to, read back.
        let group = self
            .identity
            .cgroup
            .as_ref()
            .and_then(|procs| procs.to_str().ok()?.strip_suffix("/cgroup.procs"));
        if let Some(group) = group {
            fields.push(("cgroup", group.to_owned()));
            for (file, key) in [("memory.max", "memory-max"), ("cpu.max", "cpu-max")] {
                if let Ok(value) = std::fs::read_to_string(Path::new(group).join(file)) {
                    fields.push((key, value.trim().to_owned()));
                }
            }
        }
        let status = plugin::status::encode(&fields);
        let dir = Path::new(STATUS);
        let partial = dir.join(format!(".{}", self.name()));
        let written = std::fs::create_dir_all(dir)
            .and_then(|()| std::fs::write(&partial, status))
            .and_then(|()| std::fs::rename(&partial, dir.join(self.name())));
        if let Err(err) = written {
            say!("init: writing the status of {} failed: {err}", self.path);
        }
    }

    /// Starts the program in a child process, with no signals blocked.
    pub(super) fn start(&mut self) {
        self.started = Instant::now();
        self.restart_at = None;

        let mut command = Command::new(self.path);
        command.args(&self.args);
        // Every program's output goes to its journal, but the console
        // program's: it draws on the console, which it shares with init.
        if self.path != CONSOLE {
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
        }
        // Each program runs as its own user, with only its capabilities.
        match process::spawn_as(&mut command, &self.identity) {
            // Dropping the Child neither waits for it nor stops it: init
            // reaps it with the rest.
            Ok(mut child) => {
                // The program's log writer lives as long as init: one per
                // program, shared by each start's readers.
                let writer = self.log;
                if let Some(out) = child.stdout.take() {
                    capture(out, Stream::Out, writer);
                }
                if let Some(err) = child.stderr.take() {
                    capture(err, Stream::Err, writer);
                }
                say!("init: started {} as {}", self.path, child.id());
                self.pid = Some(Pid::from(child.id()));
                self.write_status();
            }
            Err(err) => {
                say!("init: starting {} failed: {err}", self.path);
                self.ended();
            }
        }
    }

    /// Schedules a restart. One that ran long enough to count as stable
    /// starts again soon; one that keeps ending waits longer each time.
    fn ended(&mut self) {
        let now = Instant::now();
        if now.duration_since(self.started) >= STABLE {
            self.delay = RESTART_DELAY;
        }

        say!(
            "init: restarting {} in {} ms",
            self.path,
            self.delay.as_millis()
        );
        self.pid = None;
        self.restart_at = Some(now + self.delay);
        self.delay = (self.delay * 2).min(RESTART_DELAY_MAX);
        self.write_status();
    }
}
