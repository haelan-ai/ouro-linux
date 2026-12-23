// SPDX-License-Identifier: MPL-2.0

//! Kernel modules, loaded from a file with `finit_module`. The kernel
//! checks each one's signature and refuses any its build's key didn't sign.

use std::{fs::File, io, os::fd::AsRawFd, path::Path};

use crate::raw;

/// Loads the kernel module in the file at `path`, with no parameters.
pub fn load(path: &Path) -> io::Result<()> {
    let file = File::open(path)?;
    let parameters = c"";
    // SAFETY: finit_module reads the open file and the empty string, which
    // both outlive the call.
    let ret = unsafe {
        raw::syscall(
            raw::FINIT_MODULE,
            [
                file.as_raw_fd() as usize,
                parameters.as_ptr() as usize,
                0,
                0,
                0,
                0,
            ],
        )
    };
    raw::check(ret).map(drop).map_err(io::Error::from)
}
