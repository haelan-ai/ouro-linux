// SPDX-License-Identifier: MPL-2.0

//! The terminal, node messages and other clients have to agree on the
//! executable name and where to find a person's home directory. Cargo
//! takes both names from the environment or the folder it was called in,
//! so hold them to the repository's own.

use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-env-changed=CLI");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-env-changed=DISTRIBUTION");
    let config = "../.cargo/config.toml";
    println!("cargo:rerun-if-changed={config}");
    let settings = fs::read_to_string(config).expect("the repository's build settings");
    for key in ["CLI", "DISTRIBUTION"] {
        let value = env::var(key).unwrap_or_else(|_| panic!("set {key} in .cargo/config.toml"));
        let expected = format!("{key} = \"{value}\"");
        assert!(
            settings.lines().any(|line| line.trim() == expected),
            "{key} is {value:?} here, which isn't what {config} says"
        );
    }
    let name = env::var("CLI").expect("CLI, the CLI's name, set in .cargo/config.toml");
    let manifest = fs::read_to_string("Cargo.toml").expect("the package's Cargo.toml");
    let binary = manifest
        .split("[[bin]]")
        .nth(1)
        .and_then(|bin| bin.lines().find_map(|line| line.strip_prefix("name = ")))
        .map(|value| value.trim().trim_matches('"').to_owned());
    if binary.as_deref() != Some(name.as_str()) {
        panic!(
            "the binary this package makes is {binary:?}, but the build calls the CLI {name:?}: give them one name"
        );
    }
    println!("cargo:rustc-env=CLI_VARIABLE={}", name.to_uppercase());
}
