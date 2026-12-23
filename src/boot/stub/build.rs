// SPDX-License-Identifier: MPL-2.0

//! Puts the kernel and the device tree the stub carries where `main.rs`
//! includes them from: the files `STUB_KERNEL` and `STUB_DEVICETREE` name,
//! as xtask builds the stub for an image, or nothing, so the crate also
//! builds alone, for its checks.

use std::{env, fs, path::Path};

fn main() {
    let out = env::var_os("OUT_DIR").expect("cargo sets OUT_DIR");
    for (variable, file) in [("STUB_KERNEL", "kernel"), ("STUB_DEVICETREE", "devicetree")] {
        println!("cargo::rerun-if-env-changed={variable}");
        let bytes = match env::var_os(variable) {
            Some(path) => {
                println!("cargo::rerun-if-changed={}", Path::new(&path).display());
                fs::read(&path).unwrap_or_else(|err| {
                    panic!("{variable}: {}: {err}", Path::new(&path).display())
                })
            }
            None => Vec::new(),
        };
        fs::write(Path::new(&out).join(file), bytes).expect("OUT_DIR is writable");
    }
}
