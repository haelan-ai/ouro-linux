// SPDX-License-Identifier: MPL-2.0

//! Resets: a link taken down and brought up again, as an administrator
//! does with `ip link set <link> down` and `up`, which has its driver close
//! and open the device, starting its hardware again. For a link that has
//! stopped receiving with its carrier still up, at a caller's request. A client applies a
//! `network.Reset.v1.action` intent naming the link, which needs `reset`; the
//! plugin answers in `network.Reset.v1.result/<id>`: `phase=running` at
//! once, then `done` with what it saw (the link's counters before, how
//! long the carrier took to come back, and `carrier`, 1 or 0, as the
//! link's state gives it), or `failed` with `reason=`. The store keeps each an hour, and the history records it.
//!
//! ```yaml
//! api:
//!   namespace: network
//!   kind: Reset
//!   version: v1
//!   facet: action
//! spec:
//!   link: eth0
//! ```

use std::{
    error::Error,
    path::Path,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use network::reset_schema::{DESCRIPTION, LIFETIME, RESET, RESET_STATE, SHAPE};
use platform::syscall::netlink::{LINK_EVENTS, Netlink};
use store::{Collection, Event, Key, client::Client};

use crate::link;

const NAMESPACE: &str = "network";
/// How long the link is left down, and how long its carrier has to come
/// back.
const DOWN: Duration = Duration::from_secs(1);
const CARRIER: Duration = Duration::from_secs(30);
/// Takes reset intents from the store on `socket`, forever, starting again
/// on a fresh connection if one breaks.
pub fn run(socket: &Path) -> ! {
    loop {
        if let Err(err) = take(socket) {
            println!("network: taking resets failed: {err}; again in a second");
        }
        thread::sleep(Duration::from_secs(1));
    }
}

fn take(socket: &Path) -> Result<(), Box<dyn Error>> {
    let mut writer = Client::connect(socket)?;
    writer.claim_request(
        &Collection::new(NAMESPACE, RESET),
        LIFETIME,
        &config::schema::published(&SHAPE, DESCRIPTION),
        RESET_STATE.r#type(),
    )?;
    let states = RESET_STATE.r#type();
    writer.claim_unmarked_described(
        &[Collection::new(NAMESPACE, states)],
        &RESET_STATE.published(&[], &[]),
    )?;
    let mut watch = Client::connect(socket)?.watch(&Collection::new(NAMESPACE, RESET))?;
    loop {
        let Event::Created(intent) = watch.next_event()? else {
            continue;
        };
        let spec = String::from_utf8_lossy(&intent.spec).into_owned();
        let field = |name: &str| {
            spec.lines()
                .find_map(|line| line.strip_prefix(&format!("{name}: ")))
                .map(|value| value.trim().to_owned())
        };
        let requester = field("requester").unwrap_or_else(|| "someone".to_owned());
        let key = Key::new(NAMESPACE, states, &intent.key.id);
        let source = format!("{NAMESPACE}/{RESET}/{}", intent.key.id);
        // The first answer is the apply's verdict: at once.
        let running = writer.create(
            key.clone(),
            RESET_STATE.write_answer("running", &[], &requester, &source),
        )?;
        let answer = match field("link") {
            Some(link) => reset(&link),
            None => Err("a reset names its link".to_owned()),
        };
        let result = match answer {
            Ok(saw) => RESET_STATE.write_answer("done", &saw, &requester, &source),
            Err(why) => RESET_STATE.write_failed(&why, &requester, &source),
        };
        println!(
            "network: {requester} asked to reset {}: {}",
            field("link").unwrap_or_default(),
            result.text().replace('\n', ", ")
        );
        writer.update(&key, running.version, result)?;
    }
}

/// Takes `name` down and up, and says what it saw, as `key=value` lines:
/// its counters before, the counters' names after `before-`, how many
/// milliseconds its carrier took, and whether it came back.
fn reset(name: &str) -> Result<Vec<(config::schema::Name, String)>, String> {
    let socket = Netlink::route().map_err(|err| err.to_string())?;
    let find = |socket: &Netlink| -> Result<link::Link, String> {
        link::list(socket)
            .map_err(|err| err.to_string())?
            .into_iter()
            .find(|link| link.name == name)
            .ok_or_else(|| format!("there's no link {name}"))
    };
    let link = find(&socket)?;
    if !link.up {
        return Err(format!("{name} is down; a reset is for a link that's up"));
    }
    // This exact pre-reset dump is evidence. Never reuse a periodic rate.
    let before = crate::counters::current(&link).fields();
    // The kernel's link notifications wake the wait for the carrier.
    let (heard, hear) = mpsc::channel();
    let events = Netlink::route_events(LINK_EVENTS).map_err(|err| err.to_string())?;
    thread::spawn(move || {
        let mut buf = vec![0; 32 << 10];
        while events.receive(&mut buf).is_ok() && heard.send(()).is_ok() {}
    });
    link::set_up(&socket, link.index, false).map_err(|err| format!("taking {name} down: {err}"))?;
    thread::sleep(DOWN);
    link::set_up(&socket, link.index, true).map_err(|err| format!("bringing {name} up: {err}"))?;
    let started = Instant::now();
    let carrier = loop {
        if find(&socket)?.carrier {
            break true;
        }
        let left = CARRIER.saturating_sub(started.elapsed());
        if left.is_zero() || hear.recv_timeout(left).is_err() {
            break find(&socket)?.carrier;
        }
    };
    // Each counter as it was, by its name after `before-`: a counter the
    // answer doesn't describe isn't one it gives.
    let mut lines: Vec<_> = before
        .iter()
        .filter_map(|(field, value)| {
            let name = format!("before-{}", network::observed::LINK_STATE.name(*field));
            Some((RESET_STATE.named(&name)?, value.clone()))
        })
        .collect();
    lines.push((
        config::field!(RESET_STATE, "carrier"),
        u8::from(carrier).to_string(),
    ));
    lines.push((
        config::field!(RESET_STATE, "waited"),
        started.elapsed().as_millis().to_string(),
    ));
    Ok(lines)
}
