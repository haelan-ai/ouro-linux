// SPDX-License-Identifier: MPL-2.0

//! Supply the peer and session evidence a verified transport would give
//! us. The server side uses a real store with a completed inspection.
use super::*;
use crate::api::store::Reservation;
use std::fmt::Write;

fn peer(issuer: &str, leaf: u8) -> Peer {
    Peer::Tls {
        issuer: issuer.into(),
        leaf: vec![leaf],
    }
}

#[test]
fn another_session_cannot_replace_the_exporter_or_the_certificate() {
    let session = Arc::new(Session::default());
    let link = Transport::Tls {
        current: [1; 32],
        session: session.clone(),
    };
    let expected = peer("garden", 1);
    assert!(link.checked(Some(&expected)).is_none());
    assert!(session.bind(Evidence {
        peer: expected.clone(),
        exporter: [1; 32]
    }));
    assert!(!session.bind(Evidence {
        peer: peer("orchard", 1),
        exporter: [2; 32]
    }));
    assert!(link.checked(Some(&expected)).is_some());
    assert!(link.checked(Some(&peer("garden", 2))).is_none());
    assert!(Transport::Unverified.checked(None).is_none());
    assert!(
        Transport::Socket("garden".into())
            .checked(Some(&expected))
            .is_none()
    );
}

#[test]
fn connection_cases() {
    let expected = peer("garden", 1);
    let (issued, follow) = crate::server::disclosure::completed_inspection();
    let mut rows = String::from("mask\tconnected\tcontinuous\tvisible\n");
    let mut totals = [0; 3];
    for mask in 0u16..512 {
        let bit = |n: u32| mask & (1u16 << n) != 0;
        // A route (bit zero) is never an identity input.
        let shown = if bit(1) {
            expected.clone()
        } else if bit(2) {
            peer("orchard", 1)
        } else {
            peer("garden", 2)
        };
        let current = if bit(2) { [1; 32] } else { [2; 32] };
        let session = Arc::new(Session::default());
        if !bit(8) {
            assert!(session.bind(Evidence {
                peer: shown,
                exporter: if bit(3) { current } else { [1; 32] }
            }));
        }
        let link = Transport::Tls { current, session }.checked(Some(&expected));
        let mut receipt = issued.clone();
        if !bit(4) {
            receipt.engine[0] ^= 1;
        }
        if !bit(5) {
            if bit(3) {
                receipt.admission[0] ^= 1;
            } else {
                receipt.request.id.push('2');
            }
        }
        let connected = link.is_some();
        let (continuous, visible) = link
            .and_then(|_| Reservation::from(receipt).candidate().unwrap())
            .map(|parsed| follow(&parsed, bit(6), bit(7)))
            .unwrap_or_default();
        for (count, yes) in totals.iter_mut().zip([connected, continuous, visible]) {
            *count += usize::from(yes);
        }
        writeln!(
            rows,
            "{mask}\t{}\t{}\t{}",
            u8::from(connected),
            u8::from(continuous),
            u8::from(visible)
        )
        .unwrap();
    }
    if let Some(path) = std::env::var_os("CONNECTION_OUT") {
        std::fs::write(path, rows).unwrap();
    }
    assert_eq!(totals, [96, 24, 6]);
}

#[test]
fn a_retained_connector_cannot_open_a_second_stream() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut connector = once(async { Ok(7u8) });
    let uri = Uri::from_static("http://node");
    let first = connector(uri.clone());
    // Even if the first future has not completed, a concurrent request
    // cannot acquire a second stream under the original caller's checks.
    assert_eq!(
        runtime.block_on(connector(uri.clone())).unwrap_err().kind(),
        io::ErrorKind::NotConnected
    );
    assert_eq!(runtime.block_on(first).unwrap(), 7);
    assert_eq!(
        runtime.block_on(connector(uri)).unwrap_err().kind(),
        io::ErrorKind::NotConnected
    );
}

#[test]
fn a_local_review_cannot_redial_the_same_path_after_disconnect() {
    use std::{
        net::Shutdown,
        os::unix::net::{UnixListener, UnixStream},
        sync::mpsc,
        thread,
    };

    // Forward the first stream to a real store. Holding a copy of the
    // stream lets the test interrupt it without stopping the listener.
    let path = std::env::temp_dir().join(format!("review-{}.sock", std::process::id()));
    let upstream = path.with_extension("store");
    let service = UnixListener::bind(&upstream).unwrap();
    let listener = UnixListener::bind(&path).unwrap();
    let first = listener.try_clone().unwrap();
    thread::spawn(move || crate::server::serve(Arc::new(crate::Store::new()), service));
    let (send, receive) = mpsc::channel();
    let relay = thread::spawn(move || {
        let (front, _) = first.accept().unwrap();
        let back = UnixStream::connect(upstream).unwrap();
        send.send(front.try_clone().unwrap()).unwrap();
        thread::scope(|threads| {
            threads.spawn(|| {
                let _ = io::copy(&mut &front, &mut &back);
                let _ = back.shutdown(Shutdown::Both);
            });
            let _ = io::copy(&mut &back, &mut &front);
        });
    });

    let mut client = Client::connect_once(&path).unwrap();
    client.set_timeout(Some(Duration::from_secs(5)));
    let key = crate::Key::new("garden", "garden.Light.v1.state", "east");
    assert!(client.get(&key).unwrap().is_none());
    receive.recv().unwrap().shutdown(Shutdown::Both).unwrap();
    relay.join().unwrap();

    // The first failed read can discover the disconnect. A later read
    // must still fail without even connecting to another process.
    listener.set_nonblocking(true).unwrap();
    for _ in 0..2 {
        assert!(client.get(&key).is_err());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_file(path.with_extension("store")).unwrap();
}
