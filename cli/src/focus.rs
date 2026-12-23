// SPDX-License-Identifier: MPL-2.0

//! `cli focus <record>`: one record in all its facets and everything
//! connected to it (`view::focus`), printed once, or with `--watch` drawn
//! again each time the store changes; and the places a person marked in
//! the console's Focus tab, kept in `~/.cli/places`, an address a line.

use std::{
    collections::BTreeMap,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    time::Instant,
};

use store::Key;
use view::focus::{self, Focus};

use crate::endpoint::Endpoint;

/// Where marked places are kept.
fn places_file() -> PathBuf {
    crate::home::home().join("places")
}

/// The places marked before, by address.
pub fn places() -> Vec<Key> {
    std::fs::read_to_string(places_file())
        .unwrap_or_default()
        .lines()
        .filter_map(|line| focus::key(line.trim()))
        .collect()
}

/// Keeps `places`, an address a line.
pub fn keep(places: &[Key]) -> Result<(), String> {
    let text: String = places
        .iter()
        .map(|place| format!("{}\n", focus::address(place)))
        .collect();
    let file = places_file();
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(|err| format!("{}: {err}", folder.display()))?;
    }
    std::fs::write(&file, text).map_err(|err| format!("{}: {err}", file.display()))
}

/// Focuses `address` on the node at `endpoint`: its view, once, or with
/// `watch`, drawn again on every change until interrupted.
pub fn run(endpoint: &Endpoint, address: &str, watch: bool) -> Result<(), String> {
    let address = &host::address::on_node(endpoint, address)?;
    let key = focus::key(address)
        .ok_or_else(|| format!("{address}: name a record as <type> or <type>/<id>"))?;
    let node = endpoint
        .connect(Some(crate::model::TOKEN))
        .map_err(|err| err.to_string())?;
    let mut events = node
        .watch_all()
        .map_err(|err| crate::get::explain(&err.to_string()))?;
    let mut browser = view::Browser::new(view::Level::Store);
    let mut focus = Focus::default();
    focus.places = places();
    focus.go(key.clone());
    // Nothing picked: a printed view has no cursor.
    focus.pick = usize::MAX;
    let columns = columns();
    let terminal = io::stdout().is_terminal();
    loop {
        let event = events
            .next_event()
            .map_err(|err| crate::get::explain(&err.to_string()))?;
        // Draw the first view when the rows and conditions from the
        // same opening have arrived. An empty snapshot is a valid view.
        let uncounted =
            matches!(&event, store::Event::Snapshot(_)) && events.pending_conditions().is_none();
        browser.apply(event, Instant::now());
        if events.pending_conditions().is_some_and(|left| left > 0) {
            continue;
        }
        // Older nodes cannot identify their last initial condition.
        // Keep the best-effort display for those nodes. A separate read
        // can describe a later instant and cannot certify readiness.
        if uncounted {
            let mut reads = endpoint
                .connect(Some(crate::model::TOKEN))
                .map_err(|err| err.to_string())?;
            for condition in reads.conditions(None).map_err(|err| err.to_string())? {
                let held = (condition.namespace.clone(), condition.name.clone());
                browser.conditions.insert(held, (condition, None));
            }
        }
        if watch {
            events.set_timeout(None);
        }
        if !browser.rows.contains_key(&key) && !watch && !facet_held(&browser.rows, &key) {
            return Err(format!(
                "the store holds nothing at {}",
                focus::address(&key)
            ));
        }
        let (lines, _) = focus::view(&focus, &browser.rows, &browser.conditions, columns);
        let mut out = io::stdout().lock();
        if watch && terminal {
            // Drawn from the top again, the screen cleared.
            let _ = write!(out, "\x1b[H\x1b[2J");
        }
        for line in &lines {
            let _ = writeln!(out, "{}", line.text().trim_end());
        }
        let _ = out.flush();
        if !watch {
            return Ok(());
        }
    }
}

/// Whether any facet of `key`'s record is held: its kind's record with
/// that ID, whatever the facet.
fn facet_held(rows: &BTreeMap<Key, view::Row>, key: &Key) -> bool {
    let kind = store::names::family(&key.r#type);
    rows.keys().any(|held| {
        held.namespace() == key.namespace()
            && held.id == key.id
            && store::names::family(&held.r#type) == kind
    })
}

/// How wide the screen is: `COLUMNS`, or 80.
fn columns() -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|columns| columns.parse().ok())
        .unwrap_or(80)
}
