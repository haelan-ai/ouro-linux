// SPDX-License-Identifier: MPL-2.0

//! Test program for the reach fence: three programs of one user, so the
//! fence refuses and not the ordinary rule on users, each in its own
//! Landlock domain. `reach` serves a socket in its own folder and an
//! abstract one, says each signal that reaches it, and binds its socket
//! anew once. `reach-caller`, whose reach leaves `reach` out, is refused a
//! connect to its folder, a bind there, a signal to it and its abstract
//! socket. `reach-signaler` reaches it and carries KILL, so it connects,
//! its signal arrives, and it connects again after `reach` binds anew.
//! Each step prints one line `run` looks for.

use std::{
    io::ErrorKind,
    os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixListener, UnixStream},
    },
    thread,
    time::{Duration, Instant},
};

use platform::syscall::{
    process::Pid,
    signal::{self, Signal, SignalSet},
};

/// `reach`'s socket, in its own folder, and its abstract one.
const SOCKET: &str = "/run/node/run/reach/server.sock";
const ABSTRACT: &[u8] = b"reach-server";
/// Where `reach` says its PID, in its own folder.
const PID: &str = "/run/node/run/reach/pid";
/// A socket `reach-caller` tries to bind in `reach`'s folder.
const INTRUDER: &str = "/run/node/run/reach/caller.sock";
/// How long `reach` serves before it binds its socket anew.
const REBIND_AFTER: Duration = Duration::from_secs(5);

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("caller") => caller(),
        Some("signaler") => signaler(),
        _ => server(),
    }
    loop {
        thread::park();
    }
}

fn say(line: &str) {
    println!("{line}");
}

fn server() {
    signal::block(SignalSet::NONE.with(Signal::USR1));
    let _ = std::fs::remove_file(SOCKET);
    let listener = match UnixListener::bind(SOCKET) {
        Ok(listener) => listener,
        Err(err) => return say(&format!("reach: FAILED: binding its own socket: {err}")),
    };
    // (f) Its own socket, in its own folder: allowed.
    match UnixStream::connect(SOCKET) {
        Ok(_) => say("reach: connecting to its own socket was allowed"),
        Err(err) => say(&format!(
            "reach: FAILED: connecting to its own socket: {err}"
        )),
    }
    let name = SocketAddr::from_abstract_name(ABSTRACT).expect("a name");
    let abstract_socket = UnixListener::bind_addr(&name);
    if let Err(err) = &abstract_socket {
        say(&format!(
            "reach: FAILED: binding its abstract socket: {err}"
        ));
    }
    if let Err(err) = std::fs::write(PID, std::process::id().to_string()) {
        say(&format!("reach: FAILED: writing its PID: {err}"));
    }
    // Each connection, taken and dropped, on a thread of its own.
    let serve = |listener: UnixListener| thread::spawn(move || for _ in listener.incoming() {});
    serve(listener);
    thread::spawn(|| {
        loop {
            if let Ok(Some((Signal::USR1, _))) =
                signal::wait(SignalSet::NONE.with(Signal::USR1), None)
            {
                say("reach: a signal from another domain arrived");
            }
        }
    });
    // (e) Its socket bound anew, as a server's restart does.
    thread::sleep(REBIND_AFTER);
    let _ = std::fs::remove_file(SOCKET);
    thread::sleep(Duration::from_secs(2));
    match UnixListener::bind(SOCKET) {
        Ok(listener) => {
            say("reach: bound its socket anew");
            serve(listener);
        }
        Err(err) => say(&format!("reach: FAILED: binding its socket anew: {err}")),
    }
}

/// `reach`'s PID, once it says it.
fn pid() -> Pid {
    let start = Instant::now();
    loop {
        if let Some(pid) = std::fs::read_to_string(PID)
            .ok()
            .and_then(|text| text.trim().parse().ok())
        {
            return Pid::of(pid);
        }
        if start.elapsed() > Duration::from_secs(60) {
            say("reach: FAILED: reach never said its PID");
            std::process::exit(1);
        }
        thread::sleep(Duration::from_millis(200));
    }
}

fn caller() {
    let pid = pid();
    // (a) A folder not in its reach, though its user owns it: the fence.
    match UnixStream::connect(SOCKET) {
        Err(err) if err.kind() == ErrorKind::PermissionDenied => {
            say("reach-caller: connecting to a folder not in its reach was refused");
        }
        other => say(&format!(
            "reach-caller: FAILED: connecting to a folder not in its reach got {other:?}"
        )),
    }
    // (b) A bind in another program's folder, though its user owns it: its
    // mount namespace holds that folder read-only. Landlock's rule on
    // making a socket stands behind it, untested here, since the mount
    // refuses first.
    match UnixListener::bind(INTRUDER) {
        Err(err) if err.raw_os_error() == Some(30) => {
            say(
                "reach-caller: binding in another program's folder was refused: read-only in its namespace",
            );
        }
        other => say(&format!(
            "reach-caller: FAILED: binding in another program's folder got {other:?}"
        )),
    }
    // (c) A signal outside its domain, with the scope.
    match signal::send(pid, Signal::USR1) {
        Err(err) if err.to_string().contains("EPERM") || err.to_string().contains("permitted") => {
            say("reach-caller: signaling another domain was refused");
        }
        other => say(&format!(
            "reach-caller: FAILED: signaling another domain got {other:?}"
        )),
    }
    // (d) Another domain's abstract socket.
    let name = SocketAddr::from_abstract_name(ABSTRACT).expect("a name");
    match UnixStream::connect_addr(&name) {
        Err(err) if err.kind() == ErrorKind::PermissionDenied => {
            say("reach-caller: connecting to another domain's abstract socket was refused");
        }
        other => say(&format!(
            "reach-caller: FAILED: connecting to another domain's abstract socket got {other:?}"
        )),
    }
}

fn signaler() {
    let pid = pid();
    // A folder in its reach: allowed.
    match UnixStream::connect(SOCKET) {
        Ok(_) => say("reach-signaler: connecting to a folder in its reach was allowed"),
        Err(err) => say(&format!(
            "reach-signaler: FAILED: connecting to a folder in its reach: {err}"
        )),
    }
    // KILL, so no signal scope: it arrives.
    match signal::send(pid, Signal::USR1) {
        Ok(()) => say("reach-signaler: signaled another domain"),
        Err(err) => say(&format!(
            "reach-signaler: FAILED: signaling another domain: {err}"
        )),
    }
    // (e) Connected all along, through reach's socket bound anew.
    let start = Instant::now();
    let mut lost = false;
    while start.elapsed() < Duration::from_secs(90) {
        match UnixStream::connect(SOCKET) {
            Ok(_) if lost => {
                return say("reach-signaler: connected again after reach bound its socket anew");
            }
            Ok(_) => {}
            Err(_) => lost = true,
        }
        thread::sleep(Duration::from_millis(250));
    }
    say("reach-signaler: FAILED: never connected again after reach bound its socket anew");
}
