// SPDX-License-Identifier: MPL-2.0

//! inotify: the kernel says when files in a directory change, so a program
//! reads them again only then.

use std::{
    ffi::CStr,
    fs::File,
    io::Read,
    os::fd::{FromRawFd, OwnedFd},
};

use crate::{Result, raw};

const IN_CLOEXEC: usize = 0o2_000_000;

/// A file was written and closed.
pub const CLOSE_WRITE: u32 = 0x0000_0008;
/// A file was renamed into the directory.
pub const MOVED_TO: u32 = 0x0000_0080;
/// A file was created in the directory.
pub const CREATE: u32 = 0x0000_0100;
/// A file in the directory was deleted.
pub const DELETE: u32 = 0x0000_0200;

/// A watch on one path, which reads as a stream of events.
pub struct Watch(File);

impl Watch {
    /// Watches `path` for `events`, such as `CLOSE_WRITE | MOVED_TO`.
    pub fn new(path: &CStr, events: u32) -> Result<Self> {
        // SAFETY: inotify_init1 takes only flags and returns a new
        // descriptor, which `OwnedFd` then owns.
        let fd =
            raw::check(unsafe { raw::syscall(raw::INOTIFY_INIT1, [IN_CLOEXEC, 0, 0, 0, 0, 0]) })?;
        // SAFETY: the kernel just returned `fd`, open and owned by no one
        // else.
        let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
        let file = File::from(fd);
        // SAFETY: inotify_add_watch reads the NUL-terminated `path`, which
        // outlives the call.
        let ret = unsafe {
            raw::syscall(
                raw::INOTIFY_ADD_WATCH,
                [
                    std::os::fd::AsRawFd::as_raw_fd(&file) as usize,
                    path.as_ptr() as usize,
                    events as usize,
                    0,
                    0,
                    0,
                ],
            )
        };
        raw::check(ret)?;
        Ok(Self(file))
    }

    /// Waits for the next events, and returns once there are some. What
    /// they were isn't said: a watcher reads the directory again.
    pub fn wait(&mut self) -> std::io::Result<()> {
        let mut buf = [0; 4096];
        self.0.read(&mut buf).map(drop)
    }
}

/// Waits up to `wait` for `ready` to give something, looking again each
/// time something is made in `dir` (such as `/dev`, where the kernel makes
/// a device's node), so nothing polls. The watch is set before the first
/// look, so a change between the two is never missed.
pub fn until<T>(
    dir: &CStr,
    wait: std::time::Duration,
    mut ready: impl FnMut() -> Option<T>,
) -> Option<T> {
    let deadline = std::time::Instant::now() + wait;
    let (changed, heard) = std::sync::mpsc::channel();
    if let Ok(mut watch) = Watch::new(dir, CREATE | MOVED_TO | CLOSE_WRITE) {
        std::thread::spawn(move || {
            while watch.wait().is_ok() {
                if changed.send(()).is_err() {
                    return;
                }
            }
        });
    }
    loop {
        if let Some(found) = ready() {
            return Some(found);
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return None;
        }
        // Without a watch, the channel is closed: look once more at the
        // end, as a timer would.
        if heard.recv_timeout(left).is_err() {
            std::thread::sleep(deadline.saturating_duration_since(std::time::Instant::now()));
        }
    }
}
