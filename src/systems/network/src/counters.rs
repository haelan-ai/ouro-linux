// SPDX-License-Identifier: MPL-2.0

//! Generate the link readings from a single link dump and interrupt table
//! per interval. Link notifications alone cannot tell us that traffic
//! stopped. Only a second successful observation can establish that.

use crate::link::{self, Link};
use controller::Trigger;
use network::statistics::{INTERVAL, Sample, Samples};
use platform::syscall::netlink::Netlink;
use std::{
    collections::BTreeMap,
    fs, io,
    sync::{Arc, Mutex},
    thread,
    time::Instant,
};

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Identity {
    index: u32,
    name: String,
    mac: Vec<u8>,
    up: bool,
    carrier: bool,
}

impl From<&Link> for Identity {
    fn from(link: &Link) -> Self {
        Self {
            index: link.index,
            name: link.name.clone(),
            mac: link.mac.clone(),
            up: link.up,
            carrier: link.carrier,
        }
    }
}

fn sample(link: &Link, interrupts: &str) -> Sample {
    Sample::read(
        &link.statistics,
        network::interrupts(interrupts, &link.name),
    )
}

fn interrupts() -> String {
    fs::read_to_string("/proc/interrupts").unwrap_or_default()
}

pub(crate) fn current(link: &Link) -> Sample {
    sample(link, &interrupts())
}

fn snapshot() -> io::Result<BTreeMap<Identity, Sample>> {
    let links = link::list(&Netlink::route()?)?;
    let table = interrupts();
    Ok(links
        .iter()
        .map(|link| (Identity::from(link), sample(link, &table)))
        .collect())
}

#[derive(Default)]
pub(crate) struct Generator {
    latest: Arc<Mutex<Samples<Identity>>>,
}

impl Generator {
    pub(crate) fn start(&self, trigger: Trigger) {
        let latest = self.latest.clone();
        thread::spawn(move || {
            loop {
                // A failed dump invalidates the baseline for every link.
                let samples = snapshot().unwrap_or_default();
                let changed = latest.lock().unwrap().replace(Instant::now(), samples);
                if changed && !trigger.pull() {
                    return;
                }
                thread::sleep(INTERVAL);
            }
        });
    }

    pub(crate) fn latest(&self, link: &Link) -> Sample {
        let found = self
            .latest
            .lock()
            .unwrap()
            .get(&Identity::from(link))
            .cloned();
        // A link can appear between snapshots. Start with its real counts.
        found.unwrap_or_else(|| current(link))
    }
}
