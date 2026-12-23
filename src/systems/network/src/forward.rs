// SPDX-License-Identifier: MPL-2.0

//! The node's resolver: `resolv.conf` names `127.0.0.53`, where this
//! answers every lookup a program on the node makes, over UDP and TCP, by
//! passing the question on, unchanged, to the name servers the node uses
//! and the first settled reply back. It keeps no cache and changes no
//! bytes: what it adds is that each lookup is seen, and what the servers
//! said of it goes to `Resolving::heard`, so whether names resolve is
//! judged from the lookups the node really makes.

use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use controller::Trigger;

use network::resolve::{Resolving, Said, servers};

/// Where the node's resolver listens.
pub const ADDRESS: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 53);

/// How long the servers have for a question, as musl gives one: it asks
/// again after this.
const WAIT: Duration = Duration::from_secs(5);

/// The most questions passed on at once; past it, a question waits for its
/// asker to ask again.
const MOST: usize = 64;

/// Whether the resolver listens, so `resolv.conf` may name it.
static LISTENING: AtomicBool = AtomicBool::new(false);

/// Whether the node's resolver is up.
pub fn listening() -> bool {
    LISTENING.load(Ordering::Relaxed)
}

/// Answers on `ADDRESS` until the plugin ends, pulling `trigger` when what
/// the servers said of a name changes.
pub fn run(resolving: Arc<Resolving>, trigger: Trigger) {
    // Loopback may not be up yet as the plugin starts: its first run
    // brings it up, so the address is tried again until it can be had.
    let mut said = false;
    let (udp, tcp) = loop {
        match UdpSocket::bind((ADDRESS, 53))
            .and_then(|udp| Ok((udp, TcpListener::bind((ADDRESS, 53))?)))
        {
            Ok((udp, tcp)) => break (Arc::new(udp), tcp),
            Err(err) => {
                if !said {
                    println!(
                        "network: the node's resolver can't listen on {ADDRESS}:53 yet: {err}; trying again every second"
                    );
                    said = true;
                }
                thread::sleep(Duration::from_secs(1));
            }
        }
    };
    if said {
        println!("network: the node's resolver listens on {ADDRESS}:53");
    }
    LISTENING.store(true, Ordering::Relaxed);
    // resolv.conf names it from the next run on.
    trigger.pull();
    let busy = Arc::new(AtomicUsize::new(0));

    let (resolving_tcp, trigger_tcp, busy_tcp) =
        (Arc::clone(&resolving), trigger.clone(), Arc::clone(&busy));
    thread::spawn(move || {
        for stream in tcp.incoming().flatten() {
            if busy_tcp.fetch_add(1, Ordering::Relaxed) >= MOST {
                busy_tcp.fetch_sub(1, Ordering::Relaxed);
                continue;
            }
            let (resolving, trigger, busy) = (
                Arc::clone(&resolving_tcp),
                trigger_tcp.clone(),
                Arc::clone(&busy_tcp),
            );
            thread::spawn(move || {
                answer_tcp(stream, &resolving, &trigger);
                busy.fetch_sub(1, Ordering::Relaxed);
            });
        }
    });

    let mut question = [0; 512];
    loop {
        let Ok((len, asker)) = udp.recv_from(&mut question) else {
            continue;
        };
        if busy.fetch_add(1, Ordering::Relaxed) >= MOST {
            busy.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let (query, udp, resolving, trigger, busy) = (
            question[..len].to_vec(),
            Arc::clone(&udp),
            Arc::clone(&resolving),
            trigger.clone(),
            Arc::clone(&busy),
        );
        thread::spawn(move || {
            if let Some(reply) = pass_udp(&query, &resolving, &trigger) {
                let _ = udp.send_to(&reply, asker);
            }
            busy.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

/// Passes `query` to every server at once, as musl itself would, and gives
/// back the first reply that settles it, or else the last that came.
fn pass_udp(query: &[u8], resolving: &Resolving, trigger: &Trigger) -> Option<Vec<u8>> {
    let name = network::dns::question(query)?;
    let id = query.get(..2)?;
    let asked: Vec<(Ipv4Addr, UdpSocket)> = servers()
        .into_iter()
        .filter_map(|server| {
            let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
            socket.connect((server, 53)).ok()?;
            socket.set_nonblocking(true).ok()?;
            socket.send(query).ok()?;
            Some((server, socket))
        })
        .collect();
    let started = Instant::now();
    let mut last: Option<(Vec<u8>, Said)> = None;
    let mut reply = [0; 4096];
    while started.elapsed() < WAIT && !asked.is_empty() {
        for (server, socket) in &asked {
            let Ok(len) = socket.recv(&mut reply) else {
                continue;
            };
            let reply = &reply[..len];
            if reply.get(..2) != Some(id) {
                continue;
            }
            let Some(said) = Said::of(reply, *server) else {
                continue;
            };
            if matches!(said, Said::Answered(_) | Said::NoSuchName(_)) {
                heard(resolving, trigger, &name, said);
                return Some(reply.to_vec());
            }
            last = Some((reply.to_vec(), said));
        }
        thread::sleep(Duration::from_millis(5));
    }
    match last {
        Some((reply, said)) => {
            heard(resolving, trigger, &name, said);
            Some(reply)
        }
        None => {
            heard(resolving, trigger, &name, Said::NoAnswer);
            None
        }
    }
}

/// Answers one TCP connection's questions, each from the first server that
/// takes a connection and answers.
fn answer_tcp(mut asker: TcpStream, resolving: &Resolving, trigger: &Trigger) {
    let _ = asker.set_read_timeout(Some(WAIT));
    while let Some(query) = read_message(&mut asker) {
        let Some(name) = network::dns::question(&query) else {
            return;
        };
        let mut answered = None;
        let mut said = Said::NoAnswer;
        for server in servers() {
            let Ok(mut stream) = TcpStream::connect_timeout(&SocketAddr::from((server, 53)), WAIT)
            else {
                continue;
            };
            let _ = stream.set_read_timeout(Some(WAIT));
            if write_message(&mut stream, &query).is_err() {
                continue;
            }
            let Some(reply) = read_message(&mut stream) else {
                continue;
            };
            if let Some(now) = Said::of(&reply, server) {
                said = now;
            }
            let settled = matches!(said, Said::Answered(_) | Said::NoSuchName(_));
            answered = Some(reply);
            if settled {
                break;
            }
        }
        heard(resolving, trigger, &name, said);
        match answered {
            Some(reply) if write_message(&mut asker, &reply).is_ok() => {}
            _ => return,
        }
    }
}

fn heard(resolving: &Resolving, trigger: &Trigger, name: &str, said: Said) {
    if resolving.heard(name, said) {
        trigger.pull();
    }
}

/// A DNS message over TCP: its length, two bytes, then it.
fn read_message(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut length = [0; 2];
    stream.read_exact(&mut length).ok()?;
    let mut message = vec![0; usize::from(u16::from_be_bytes(length))];
    stream.read_exact(&mut message).ok()?;
    Some(message)
}

fn write_message(stream: &mut TcpStream, message: &[u8]) -> std::io::Result<()> {
    let length = u16::try_from(message.len()).map_err(std::io::Error::other)?;
    stream.write_all(&length.to_be_bytes())?;
    stream.write_all(message)
}
