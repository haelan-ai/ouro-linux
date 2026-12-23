// SPDX-License-Identifier: MPL-2.0

//! Puts the kernel and the device tree the stub carries where `main.rs`
//! includes them from. For each input xtask supplies a path and its SHA-256.
//! The crate also builds alone for its checks, carrying neither file.

use std::{env, fs, path::Path};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("uefi")
        && env::var("DEBUG").as_deref() == Ok("false")
    {
        // The PE timestamp comes from the source epoch. Even a stripped
        // image otherwise carries a PDB identifier tied to the build path.
        println!("cargo::rerun-if-env-changed=SOURCE_DATE_EPOCH");
        println!("cargo::rustc-link-arg-bin=stub=/debug:none");
    }
    let out = env::var_os("OUT_DIR").expect("cargo sets OUT_DIR");
    for (variable, file) in [("STUB_KERNEL", "kernel"), ("STUB_DEVICETREE", "devicetree")] {
        // A reproducible build can replace a file and preserve its timestamp.
        let digest = format!("{variable}_SHA256");
        println!("cargo::rerun-if-env-changed={variable}");
        println!("cargo::rerun-if-env-changed={digest}");
        let bytes = match env::var_os(variable) {
            Some(path) => {
                assert!(
                    env::var_os(&digest).is_some_and(|value| !value.is_empty()),
                    "{variable} requires {digest} from xtask"
                );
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
