// SPDX-License-Identifier: MPL-2.0

//! Every local program reaches the same record store through this socket.
//! The startup order matters. The node must know the language of its
//! records and who may write them before a program can make a claim.

mod bootstrap;
mod conditions;
mod release;
mod trust;

use std::{fs, io::ErrorKind, os::unix::net::UnixListener, path::Path, process};

use store::SOCKET;

fn main() {
    let node = bootstrap::load();
    let listener = listen();

    // The server passes its admitted inventory to the service constructor.
    // No request is served until the services agree with that inventory.
    if let Err(err) = node.serve(listener, bootstrap::services) {
        fail(&format!("serving failed: {err}"));
    }
}

/// Binding the socket lets local programs connect. The server checks
/// each peer's identity and the rights needed for each operation.
fn listen() -> UnixListener {
    let dir = Path::new(SOCKET)
        .parent()
        .expect("the socket is in a directory");
    if let Err(err) = fs::create_dir_all(dir) {
        fail(&format!("creating {} failed: {err}", dir.display()));
    }

    // A socket left by an earlier run would make binding fail.
    match fs::remove_file(SOCKET) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => fail(&format!("removing the old {SOCKET} failed: {err}")),
    }

    let listener = match UnixListener::bind(SOCKET) {
        Ok(listener) => listener,
        Err(err) => fail(&format!("listening on {SOCKET} failed: {err}")),
    };
    if let Err(err) =
        std::fs::set_permissions(SOCKET, std::os::unix::fs::PermissionsExt::from_mode(0o666))
    {
        fail(&format!("opening {SOCKET} to every program failed: {err}"));
    }
    listener
}

fn fail(why: &str) -> ! {
    println!("state: {why}");
    process::exit(1)
}
