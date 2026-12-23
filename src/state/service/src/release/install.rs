// SPDX-License-Identifier: MPL-2.0

//! Installing a node also requires an identity, configuration and disk.
//! The installer starts when the staged image receives its final name.
//! An install request completes when the installer reports an outcome.

use std::{fs, path::Path, sync::Arc};

use store::{Store, server};

use super::Incoming;

const INSTALLING: &str = "/run/node/stage/install";
const IDENTITY: &str = "identity";
const CONFIG: &str = "config";
const DISK: &str = "disk";
/// Only an explicit confirmation creates this marker.
const ERASE: &str = "erase";
/// Optional size in bytes for the disk's state partition.
const STATE_SIZE: &str = "state-size";

/// Allow time for the installer to write the disk and publish its verdict.
const WRITING: std::time::Duration = std::time::Duration::from_secs(600);

/// Stable disk names and the kernel's view of the block devices.
const BY_ID: &str = "/dev/disk/by-id";
const SYS_BLOCK: &str = "/sys/class/block";

pub(crate) struct Installing(pub(crate) Arc<Store>);

struct Install {
    incoming: Incoming,
    store: Arc<Store>,
    /// Ignore the version already present before this transfer.
    before: Option<u64>,
}

/// An earlier attempt may already have left a record at this key.
fn verdict() -> store::Key {
    store::Key::new("install", "install.Install.v1.state", "default")
}

impl Installing {
    /// Show the installer each link's carrier and current addresses.
    fn links(&self) -> String {
        let addresses = self.0.list(&store::Collection::new(
            "network",
            "network.Address.v1.state",
        ));
        let mut lines = Vec::new();
        for link in self
            .0
            .list(&store::Collection::new("network", "network.Link.v1.state"))
        {
            let name = &link.key.id;
            if name == "lo" {
                continue;
            }
            let carrier = store::Read::of(&link.spec).get("carrier") == Some("1");
            let mut line = format!("link={name} carrier={}", u8::from(carrier));
            for address in &addresses {
                if let Some(address) = address.key.id.strip_prefix(&format!("{name}:")) {
                    line.push_str(&format!(" address={address}"));
                }
            }
            lines.push(line);
        }
        lines.join("\n")
    }

    /// A preview lists all prerequisites. When installation starts, the
    /// first unmet requirement explains the refusal.
    fn prerequisites(&self) -> (String, Option<String>) {
        let mut lines = Vec::new();
        let mut refused = None;
        for claimed in self.0.prerequisites() {
            for record in self.0.list(claimed) {
                let read = store::Read::of(&record.spec);
                let field = |key: &str| read.get(key).unwrap_or_default().to_owned();
                let name = format!("{}/{}", record.key.namespace, record.key.id);
                let mut line = format!(
                    "prerequisite={name} holds={} needed={}",
                    field("holds"),
                    field("needed")
                );
                let why = field("why");
                if !why.is_empty() {
                    line.push_str(&format!(" why={why}"));
                }
                if config::prerequisite::refuses(&String::from_utf8_lossy(&record.spec))
                    && refused.is_none()
                {
                    refused = Some(format!(
                        "{name} doesn't hold: {}",
                        if why.is_empty() {
                            field("description")
                        } else {
                            why
                        }
                    ));
                }
                lines.push(line);
            }
        }
        (lines.join("\n"), refused)
    }

    /// Resolve the caller's name to the stable ID the installer will use.
    /// An existing node on that disk requires explicit consent to erase it.
    fn disk(&self, name: &str, erase: bool) -> Result<String, String> {
        let disks = layout::disks(Path::new(BY_ID), Path::new(SYS_BLOCK));
        let aliases = layout::aliases(Path::new(BY_ID));
        let disk = layout::resolve(name, &disks, &aliases)?.by_id.clone();
        let holds = self.0.get(&verdict()).is_some_and(|record| {
            store::Read::of(&record.spec)
                .all("holds")
                .any(|d| d == disk)
        });
        if holds && !erase {
            return Err(layout::HOLDS_NODE.to_owned());
        }
        Ok(disk)
    }
}

impl server::Install for Installing {
    fn check(&self, disk: &str, erase: bool) -> Result<String, String> {
        self.disk(disk, erase)?;
        let (prerequisites, _) = self.prerequisites();
        Ok([self.links(), prerequisites]
            .into_iter()
            .filter(|lines| !lines.is_empty())
            .collect::<Vec<_>>()
            .join("\n"))
    }

    fn begin(
        &self,
        release: server::Release,
        identity: &[u8],
        config: &[u8],
        disk: &str,
        state: Option<u64>,
        erase: bool,
    ) -> Result<Box<dyn server::Receiving>, String> {
        let disk = &self.disk(disk, erase)?;
        // Check again before staging. The machine may have changed since preview.
        if let (_, Some(why)) = self.prerequisites() {
            return Err(format!("this machine can't take a node yet: {why}"));
        }
        let size = release.size;
        let incoming = Incoming::begin(Path::new(INSTALLING), release)?;
        let dir = Path::new(INSTALLING);
        fs::write(dir.join(IDENTITY), identity)
            .and_then(|()| fs::write(dir.join(CONFIG), config))
            .and_then(|()| fs::write(dir.join(DISK), disk))
            .and_then(|()| match erase {
                true => fs::write(dir.join(ERASE), ""),
                false => fs::remove_file(dir.join(ERASE)).or(Ok(())),
            })
            .and_then(|()| match state {
                Some(state) => fs::write(dir.join(STATE_SIZE), state.to_string()),
                None => fs::remove_file(dir.join(STATE_SIZE)).or(Ok(())),
            })
            .map_err(|err| err.to_string())?;
        println!("state: receiving an install of {size} bytes for {disk}");
        let before = self.0.get(&verdict()).map(|record| record.version);
        Ok(Box::new(Install {
            incoming,
            store: Arc::clone(&self.0),
            before,
        }))
    }
}

impl server::Receiving for Install {
    fn write(&mut self, chunk: &[u8]) -> Result<(), String> {
        self.incoming.write(chunk)
    }

    fn extension(&mut self, name: &str, size: u64) -> Result<(), String> {
        self.incoming.extension(name, size)
    }

    /// Wait for a fresh installation result after publishing the image.
    fn finish(self: Box<Self>) -> Result<(), String> {
        let Install {
            incoming,
            store,
            before,
        } = *self;
        // Subscribe first so even an immediate reply reaches this watcher.
        let words = store.watch(&store::Collection::new(
            "install",
            "install.Install.v1.state",
        ));
        incoming.finish()?;
        println!("state: the install is staged for the install plugin");
        let deadline = std::time::Instant::now() + WRITING;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let records = match words.recv_timeout(left) {
                Ok(store::Event::Snapshot(records)) => records,
                Ok(store::Event::Created(record) | store::Event::Updated(record)) => vec![record],
                Ok(_) => continue,
                Err(_) => return Err("the install plugin didn't write the disk in time".to_owned()),
            };
            for record in records {
                if Some(record.version) == before || record.key != verdict() {
                    continue;
                }
                let spec = String::from_utf8_lossy(&record.spec).into_owned();
                let read = store::Read::of(spec.as_bytes());
                let field = |name: &str| read.get(name).map(str::to_owned);
                match field("phase").as_deref() {
                    Some("done") => return Ok(()),
                    Some("failed") => {
                        return Err(field("reason").unwrap_or_else(|| "it failed".to_owned()));
                    }
                    _ => {}
                }
            }
        }
    }
}
