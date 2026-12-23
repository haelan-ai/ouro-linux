// SPDX-License-Identifier: MPL-2.0

//! The same socket and kernel identity check for either GPU build.

use platform::syscall::identity::users;
use std::{
    fs,
    os::unix::net::{UnixListener, UnixStream},
};

pub fn listen(accept: impl Fn(UnixStream)) {
    let _ = fs::remove_file(offload::SOCKET);
    let listener = match UnixListener::bind(offload::SOCKET) {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("gpu: serving on {}: {err}", offload::SOCKET);
            std::process::exit(1);
        }
    };
    // Connecting takes write permission on the socket, which the inference
    // plugin's user hasn't on a socket made under the default umask: open
    // it to all, as state and trust do theirs; who may use it is checked
    // per connection, by the caller's user (`socket::peer`).
    if let Err(err) = fs::set_permissions(
        offload::SOCKET,
        std::os::unix::fs::PermissionsExt::from_mode(0o666),
    ) {
        eprintln!("gpu: opening {} to callers: {err}", offload::SOCKET);
        std::process::exit(1);
    }
    println!("gpu: serving on {}", offload::SOCKET);
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(stream) => stream,
            Err(err) => {
                eprintln!("gpu: accepting: {err}");
                continue;
            }
        };
        match platform::syscall::socket::peer(&stream) {
            Ok((_, users::INFERENCE, _)) => {}
            Ok((pid, uid, _)) => {
                eprintln!("gpu: refused process {pid}, user {uid}: only inference may");
                continue;
            }
            Err(err) => {
                eprintln!("gpu: the caller's user: {err}");
                continue;
            }
        }
        accept(stream);
    }
}
