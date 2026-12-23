// SPDX-License-Identifier: MPL-2.0

//! Test program: its declaration names one port, `bind=tcp/80`, so
//! Landlock fences its network to binding that alone; it binds another,
//! which must be refused. Then it waits, so the node can be ready, and
//! `run` reads its limits from `node.Program.v1.state/fence`.

use std::{io::ErrorKind, net::TcpListener, process, thread};

/// A port its declaration doesn't name.
const UNDECLARED: &str = "0.0.0.0:8081";

fn main() {
    match TcpListener::bind(UNDECLARED) {
        Err(err) if err.kind() == ErrorKind::PermissionDenied => {
            println!(
                "fence: binding tcp/8081, which its declaration doesn't name, was refused: {err}"
            );
        }
        other => {
            println!(
                "fence: FAILED: binding tcp/8081, which its declaration doesn't name, got {other:?}"
            );
            process::exit(1);
        }
    }
    loop {
        thread::park();
    }
}
