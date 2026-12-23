// SPDX-License-Identifier: MPL-2.0

//! The lookup plugin: one thing a node can be asked to do once.
//!
//! It owns the `lookup` namespace, and offers one intent with a lifetime,
//! `lookup.Name.v1`: look a name up with the name servers the node has.
//! Offering it is all it takes for three readers to have it at once: a
//! person, who applies it; `ouro`, which reads its fields from the
//! schema the store publishes; and an agent, whose document can name it
//! as a tool.
//!
//! ```sh
//! ouro apply name.yaml
//! ouro get lookup.Name.v1.state
//! ```
//!
//! It answers twice under the intent's own ID: `phase=running` at once,
//! which is what lets the apply return, then `phase=done` with an
//! `address=` line each, or `phase=failed` with `reason=`. The store
//! removes the intent and its answer when their lifetime is over.

use std::{
    error::Error,
    net::{IpAddr, ToSocketAddrs},
    path::Path,
    sync::mpsc,
    thread,
    time::Duration,
};

use lookup::{LIFETIME, NAME, NAME_STATE, NAMESPACE, PATIENCE, answer, field, host, schema};
use store::{Collection, Event, Key, SOCKET, client::Client};

fn main() {
    loop {
        if let Err(err) = take(Path::new(SOCKET)) {
            println!("lookup: taking lookups failed: {err}; again in a second");
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// Offers the intent, then takes each one asked for, in turn, until the
/// connection breaks.
fn take(socket: &Path) -> Result<(), Box<dyn Error>> {
    let mut writer = Client::connect(socket)?;
    // The intent: how long one is kept (applying one takes x on it), and what
    // it is, for the store to publish.
    writer.claim_request(
        &Collection::new(NAMESPACE, NAME),
        LIFETIME,
        &schema(),
        NAME_STATE,
    )?;
    // And somewhere to answer.
    writer.claim_described(
        &[Collection::new(NAMESPACE, NAME_STATE)],
        &lookup::ANSWER.published(&[], &[]),
    )?;
    println!("lookup: offering {NAME}");

    let mut watch = Client::connect(socket)?.watch(&Collection::new(NAMESPACE, NAME))?;
    loop {
        // Each one asked for arrives as a new record of the type.
        let Event::Created(intent) = watch.next_event()? else {
            continue;
        };
        let spec = String::from_utf8_lossy(&intent.spec).into_owned();
        // The intake added who asked. The answer says so, and names the
        // intent as its cause, as every state record names what made it.
        let requester = field(&spec, "requester").unwrap_or_else(|| "someone".to_owned());
        let key = Key::new(NAMESPACE, NAME_STATE, &intent.key.id);
        let source = format!("{NAMESPACE}/{NAME}/{}", intent.key.id);
        // The first answer is the apply's verdict, so it comes at once.
        let running = writer.create(
            key.clone(),
            lookup::ANSWER.write_answer("running", &[], &requester, &source),
        )?;
        let found = match field(&spec, "name") {
            Some(name) => host(&name)
                .map(str::to_owned)
                .and_then(|name| resolve(&name)),
            None => Err("a lookup names what to look up".to_owned()),
        };
        let result = answer(found, &requester, &source);
        println!(
            "lookup: {requester} asked, as {}: {}",
            intent.key.id,
            result.text().replace('\n', ", ")
        );
        writer.update(&key, running.version, result)?;
    }
}

/// The addresses `name` has, by the name servers the node uses, giving up
/// after [`PATIENCE`].
fn resolve(name: &str) -> Result<Vec<IpAddr>, String> {
    let (send, heard) = mpsc::channel();
    let host = name.to_owned();
    // On a thread of its own: the system's resolver waits as long as it
    // likes, and the next lookup mustn't wait with it.
    thread::spawn(move || {
        let found = (host.as_str(), 0)
            .to_socket_addrs()
            .map(|found| found.map(|address| address.ip()).collect::<Vec<_>>())
            .map_err(|err| err.to_string());
        let _ = send.send(found);
    });
    match heard.recv_timeout(PATIENCE) {
        Ok(Ok(found)) if found.is_empty() => Err(format!("{name} has no addresses")),
        Ok(Ok(found)) => Ok(found),
        Ok(Err(why)) => Err(format!("looking {name} up: {why}")),
        Err(_) => Err(format!(
            "no name server answered in {} s",
            PATIENCE.as_secs()
        )),
    }
}
