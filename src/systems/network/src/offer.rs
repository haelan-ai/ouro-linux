// SPDX-License-Identifier: MPL-2.0

//! Offers: what a DHCP server on a link would offer the node (address,
//! router, name servers), asked without changing anything, for
//! clients comparing the live offer with the configuration. A client applies a `network.Offer.v1.check` intent naming the
//! link, which needs `probe`, since it puts packets on the wire; the plugin
//! sends a discover and answers with the offer, with no request, so no
//! lease is taken, in `network.Offer.v1.result/<id>`: `phase=running` at
//! once, then `done` with the offer, or `failed` with `reason=`. The store
//! keeps each a few minutes. It pairs with `network.Lease.v1.state`: an
//! offer is what a server would give, a lease what the node took.
//!
//! ```yaml
//! api:
//!   namespace: network
//!   kind: Offer
//!   version: v1
//!   facet: check
//! spec:
//!   link: eth0
//! ```

use std::{error::Error, fs, path::Path, thread, time::Duration};

use config::schema::{Described, Field, Nature, Observed, Shape};
use store::{Collection, Event, Key, client::Client};

const NAMESPACE: &str = "network";
const OFFER: &str = "network.Offer.v1.check";
/// How long the store keeps one.
const LIFETIME: Duration = Duration::from_secs(5 * 60);
/// An offer's fields, published with its class.
static SHAPE: Shape = Shape::Map(&[Field {
    name: "link",
    shape: Shape::Text,
    required: true,
    description: "the link to ask on, such as eth0",
}]);
/// An offer's answer, `network.Offer.v1.result/<id>`, and each field it
/// may hold.
const OFFERED: Described = Described::new_answer(
    "network.Offer.v1.result",
    "what a DHCP server on a link offered the node when asked, without taking a lease",
    &[
        Observed {
            name: "phase",
            shape: Shape::Choice(&["running", "done", "failed"]),
            nature: Nature::Fact,
            description: "running while it asks, then done with the offer, or failed",
        },
        Observed {
            name: "reason",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "why it failed",
        },
        Observed {
            name: "server",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the DHCP server that answered",
        },
        Observed {
            name: "address",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the address and prefix it offered, such as 10.0.2.15/24",
        },
        Observed {
            name: "router",
            shape: Shape::List(&Shape::Text),
            nature: Nature::Fact,
            description: "the router it offered",
        },
        Observed {
            name: "nameserver",
            shape: Shape::List(&Shape::Text),
            nature: Nature::Fact,
            description: "a name server it offered, one line each",
        },
        Observed {
            name: "seconds",
            shape: Shape::Integer {
                min: 0,
                max: u32::MAX as i64,
            },
            nature: Nature::Fact,
            description: "how long the lease it offered would last",
        },
        Observed {
            name: "requester",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "who asked",
        },
    ],
);

/// What asking for an offer does, in a line.
const DESCRIPTION: &str = "asks what a DHCP server on a link would offer the node, taking no lease; the offer is in network.Offer.v1.result";

/// Takes offer intents from the store on `socket`, forever, starting again
/// on a fresh connection if one breaks.
pub fn run(socket: &Path) -> ! {
    loop {
        if let Err(err) = take(socket) {
            println!("network: taking offers failed: {err}; again in a second");
        }
        thread::sleep(Duration::from_secs(1));
    }
}

fn take(socket: &Path) -> Result<(), Box<dyn Error>> {
    let mut writer = Client::connect(socket)?;
    writer.claim_request(
        &Collection::new(NAMESPACE, OFFER),
        LIFETIME,
        &config::schema::published(&SHAPE, DESCRIPTION),
        OFFERED.r#type(),
    )?;
    let states = OFFERED.r#type();
    writer.claim_unmarked_described(
        &[Collection::new(NAMESPACE, states)],
        &OFFERED.published(&[], &[]),
    )?;
    let mut watch = Client::connect(socket)?.watch(&Collection::new(NAMESPACE, OFFER))?;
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
        let source = format!("{NAMESPACE}/{OFFER}/{}", intent.key.id);
        // The first answer is the apply's verdict: at once.
        let running = writer.create(
            key.clone(),
            OFFERED.write_answer("running", &[], &requester, &source),
        )?;
        let answer = match field("link") {
            Some(link) => dhcp(&link),
            None => Err("an offer names its link".to_owned()),
        };
        let result = match answer {
            Ok(heard) => OFFERED.write_answer("done", &heard, &requester, &source),
            Err(why) => OFFERED.write_failed(&why, &requester, &source),
        };
        println!(
            "network: {requester} asked for an offer on {}: {}",
            intent.key.id,
            result.text().replace('\n', ", ")
        );
        writer.update(&key, running.version, result)?;
    }
}

/// What a DHCP server on `link` would offer, as the answer's fields.
fn dhcp(link: &str) -> Result<Vec<(config::schema::Name, String)>, String> {
    let mac = mac(link)?;
    match crate::lease::offer(link, mac) {
        Ok(Some(offer)) => {
            let mut lines = vec![
                (config::field!(OFFERED, "server"), offer.server.to_string()),
                (
                    config::field!(OFFERED, "address"),
                    format!("{}/{}", offer.address, offer.prefix),
                ),
            ];
            lines.extend(
                offer
                    .router
                    .map(|router| (config::field!(OFFERED, "router"), router.to_string())),
            );
            lines.extend(
                offer
                    .nameservers
                    .iter()
                    .map(|ns| (config::field!(OFFERED, "nameserver"), ns.to_string())),
            );
            lines.push((
                config::field!(OFFERED, "seconds"),
                offer.seconds.to_string(),
            ));
            Ok(lines)
        }
        Ok(None) => Err(format!("no DHCP server on {link} offered anything")),
        Err(err) => Err(format!("asking on {link}: {err}")),
    }
}

/// `link`'s hardware address, as the kernel gives it.
fn mac(link: &str) -> Result<[u8; 6], String> {
    if link.is_empty() || link.contains(['/', '.']) {
        return Err(format!("{link} isn't a link's name"));
    }
    let text = fs::read_to_string(format!("/sys/class/net/{link}/address"))
        .map_err(|_| format!("there's no link {link}"))?;
    let bytes: Vec<u8> = text
        .trim()
        .split(':')
        .filter_map(|b| u8::from_str_radix(b, 16).ok())
        .collect();
    bytes
        .try_into()
        .map_err(|_| format!("{link} has no Ethernet address"))
}
