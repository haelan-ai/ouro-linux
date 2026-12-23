// SPDX-License-Identifier: MPL-2.0

//! Clients agree on the prefix for home, credentials and organization settings.
fn main() {
    println!("cargo:rerun-if-env-changed=CLI");
    let name = std::env::var("CLI").expect("set CLI in the client's .cargo/config.toml");
    println!("cargo:rustc-env=CLI_VARIABLE={}", name.to_uppercase());
}
