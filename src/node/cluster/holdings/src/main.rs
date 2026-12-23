// SPDX-License-Identifier: MPL-2.0

//! The cluster system's holdings program: fetches the files the node's
//! programs want from the cluster's members that hold them (see the
//! library).
//!
//! It serves the holder protocol on `store::HOLDINGS_SOCKET` to the node's
//! programs, each only for files of the namespaces its declaration owns,
//! and never for a member: what it fetches from members, it doesn't pass
//! on to them.
//! Asked for a file's chunks, it asks every member that affirms and isn't
//! quarantined, and keeps each that gives the same list. Asked for a range,
//! it reads it from all of those at once (`holdings::fetch`).
//!
//! When no member holds the file, one of the nodes that want it fetches it
//! from its source and the rest wait to fetch it from that one: the herd.
//! Only nodes that want the file draw: the asker, and each member that
//! says it wants it too, each with the weight its own program gives from
//! its own published facts. The draw is the file's (`chunks::draw_straws`), keyed
//! by the digest of each node's certificate, which every member knows of
//! every other alike. A node that draws first is told no member holds the
//! file, so its program fetches it from its source; one further back is
//! told the file is coming, and asks again, until a member holds it, or a
//! grace for each node ahead of it has passed with none fetching it
//! (`holdings::turn`), when it is told none holds it after all. While any
//! member says it is fetching the file, every other waits. Two nodes that
//! briefly see different members both fetch it, which costs a second
//! download and no more, so the draw is crude: no terms, no votes.
//!
//! It reaches a member through the cluster's carrier, on the member's
//! socket (`store::member_socket`), which carries each call as this node
//! over a session whose certificate is the one the member showed when its
//! quote was bound to its session: the `certificate` of its observed
//! state. A member that stops affirming is
//! asked nothing more; one that was already reading finishes the chunk it
//! was given, which is checked as any other.

use std::{
    collections::BTreeMap,
    io,
    os::unix::{fs::PermissionsExt, net::UnixListener},
    process,
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

use chunks::Chunks;
use cluster::{MEMBER, MEMBER_STATE, NAMESPACE, identity};
use config::Document;
use holdings::{Source, fetch, turn};
use store::{
    Collection, HOLDINGS_SOCKET, TRUST_SOCKET,
    api::holder::{ChunkList, File},
    client::Client,
    server,
};

/// How long a member, or trust, has to answer.
const TIMEOUT: Duration = Duration::from_secs(10);

fn main() {
    let inventory = plugin::Inventory::load().unwrap_or_else(|why| {
        println!("holdings: refusing the program inventory: {why}");
        std::process::exit(1)
    });
    let callers = inventory
        .programs()
        .iter()
        .map(|declared| declared.user)
        .collect();
    let holdings = Holdings {
        inventory,
        lists: Mutex::default(),
        waiting: Mutex::default(),
    };
    let _ = std::fs::remove_file(HOLDINGS_SOCKET);
    let served = UnixListener::bind(HOLDINGS_SOCKET)
        // Each program asks as its own user; `may` checks which.
        .and_then(|listener| {
            std::fs::set_permissions(HOLDINGS_SOCKET, std::fs::Permissions::from_mode(0o666))?;
            Ok(listener)
        })
        .and_then(|listener| server::serve_holder(holdings, listener, callers));
    if let Err(err) = served {
        println!("holdings: serving {HOLDINGS_SOCKET} failed: {err}");
    }
    process::exit(1)
}

/// A member to fetch from: its name, which names its socket, and the
/// SHA-256 of the certificate it attested over, which also places it in
/// each herd.
type Peer = store::carry::Member;

struct Holdings {
    /// What each program may ask for: the namespaces its declaration owns.
    inventory: plugin::Inventory,
    /// Each file's chunk list, and the members that gave it, by its
    /// SHA-256: asked for once, until a read finds none of them serving.
    lists: Mutex<BTreeMap<[u8; 32], Listed>>,
    /// When this node began waiting on each file's herd, by its SHA-256.
    waiting: Mutex<BTreeMap<[u8; 32], Instant>>,
}

/// What the members say of a file.
enum Asked {
    /// Its chunk list, and the members that gave it.
    Held(Listed),
    /// It's coming, and why: ask again later.
    Coming(String),
}

/// A file's chunk list, and the members that gave it.
type Listed = (Chunks, Vec<Peer>);

impl server::Holder for Holdings {
    fn may(&self, file: &File, caller: u32) -> Result<(), String> {
        if !file.member.is_empty() {
            return Err("files fetched from members go to this node's programs alone".to_owned());
        }
        let owns = self.inventory.programs().iter().any(|declared| {
            declared.user == caller && declared.namespaces.contains(&file.namespace)
        });
        if caller == 0 || owns {
            Ok(())
        } else {
            Err(format!(
                "user {caller} doesn't own {}, so may not fetch its files",
                file.namespace
            ))
        }
    }

    fn chunks(
        &self,
        held: &Collection,
        sha256: [u8; 32],
        weight: u64,
    ) -> Result<ChunkList, String> {
        match self.ask(held, sha256, weight)? {
            Asked::Held((list, _)) => Ok(ChunkList {
                length: list.length,
                size: list.size,
                digests: list.digests.iter().map(|digest| digest.to_vec()).collect(),
                ..ChunkList::default()
            }),
            Asked::Coming(why) => Ok(ChunkList {
                coming: why,
                ..ChunkList::default()
            }),
        }
    }

    fn length(&self, held: &Collection, sha256: [u8; 32]) -> Result<u64, String> {
        Ok(self.held(held, sha256)?.0.length)
    }

    fn read(
        &self,
        held: &Collection,
        sha256: [u8; 32],
        offset: u64,
        length: u64,
        emit: &mut dyn FnMut(Vec<u8>) -> bool,
    ) -> Result<(), String> {
        let (list, peers) = self.held(held, sha256)?;
        let mut sources: Vec<Box<dyn Source>> = Vec::new();
        let mut why = String::new();
        for peer in &peers {
            match reach(peer) {
                Ok(client) => sources.push(Box::new(Member {
                    client,
                    held: held.clone(),
                    sha256,
                })),
                Err(err) => why = err,
            }
        }
        let fetched = fetch(&list, sources, offset, length, &hash, emit);
        if let Err(err) = fetched {
            // The members that held it may not any more: asked again next time.
            lock(&self.lists).remove(&sha256);
            return Err(match why.is_empty() {
                true => err.to_string(),
                false => format!("{err}; {why}"),
            });
        }
        Ok(())
    }
}

impl Holdings {
    /// The chunk list of the file named `sha256`, a record of `held`, and
    /// the members that gave it, which a member must hold whole.
    fn held(&self, held: &Collection, sha256: [u8; 32]) -> Result<Listed, String> {
        match self.ask(held, sha256, 0)? {
            Asked::Held(listed) => Ok(listed),
            Asked::Coming(why) => Err(format!("no member holds it whole yet: {why}")),
        }
    }

    /// What the members say of the file named `sha256`, a record of
    /// `held`: its chunk list, kept from when they last gave it, or asked
    /// of them; or, for an asker whose weight in the file's herd is
    /// `weight`, that it's coming, by the herd's rule. Fails when no member
    /// holds it and it's the asker's turn to fetch it, or the asker isn't
    /// in the draw.
    fn ask(&self, held: &Collection, sha256: [u8; 32], weight: u64) -> Result<Asked, String> {
        if let Some(kept) = lock(&self.lists).get(&sha256) {
            return Ok(Asked::Held(kept.clone()));
        }
        let peers = affirming()?;
        let credentials = identity::credentials()?;
        let (mut list, mut holders, mut fetching, mut why) =
            (None::<Chunks>, Vec::new(), Vec::new(), Vec::new());
        // The members that want it too, with their weights in its herd.
        let mut drawing: Vec<(&Peer, u64)> = Vec::new();
        for peer in &peers {
            let given = reach(peer).and_then(|mut client| {
                client
                    .chunks(held, &sha256, 0)
                    .map_err(|err| err.to_string())
            });
            let given = match given {
                Ok(given) if !given.coming.is_empty() => {
                    fetching.push(peer.name.clone());
                    continue;
                }
                Ok(given) if given.digests.is_empty() && given.weight > 0 => {
                    drawing.push((peer, given.weight));
                    continue;
                }
                Ok(given) => chunk_list(&given),
                Err(err) => Err(err),
            };
            match given {
                Ok(given) if list.as_ref().is_none_or(|list| *list == given) => {
                    list = Some(given);
                    holders.push(peer.clone());
                }
                // Another list for the same file: one of the two leads to
                // the wrong file, and the first is kept, crude as that is;
                // the asker's check of the whole file finds out.
                Ok(_) => why.push(format!("{} gave another chunk list", peer.name)),
                Err(err) => why.push(format!("{}: {err}", peer.name)),
            }
        }
        if let Some(list) = list {
            lock(&self.waiting).remove(&sha256);
            let kept = (list, holders);
            lock(&self.lists).insert(sha256, kept.clone());
            return Ok(Asked::Held(kept));
        }
        if !fetching.is_empty() {
            return Ok(Asked::Coming(format!(
                "{} fetching it",
                fetching.join(", ")
            )));
        }
        let missing = match why.is_empty() {
            true => "no member holds it".to_owned(),
            false => format!("no member holds it: {}", why.join("; ")),
        };
        if weight == 0 || drawing.is_empty() {
            return Err(missing);
        }
        // The herd's draw, over this node and the members that want the
        // file too: how many draw ahead of this one.
        let certificate =
            release::der(&credentials.certificate).ok_or("this node's certificate isn't PEM")?;
        let mine = hash(&certificate).map_err(|err| err.to_string())?;
        let mut entrants: Vec<(&[u8], u64)> = drawing
            .iter()
            .map(|(peer, weight)| (&peer.certificate[..], *weight))
            .collect();
        entrants.push((&mine, weight));
        let drawn = chunks::draw_straws(&sha256, &entrants, hash).map_err(|err| err.to_string())?;
        let ahead = drawn
            .iter()
            .position(|&index| index == drawing.len())
            .unwrap_or_default();
        let began = *lock(&self.waiting)
            .entry(sha256)
            .or_insert_with(Instant::now);
        if !turn(ahead, began.elapsed()) {
            let names: Vec<&str> = drawn[..ahead]
                .iter()
                .map(|&index| drawing[index].0.name.as_str())
                .collect();
            return Ok(Asked::Coming(format!(
                "{} drew ahead of this node to fetch it first",
                names.join(", ")
            )));
        }
        lock(&self.waiting).remove(&sha256);
        Err(missing)
    }
}

/// The members that affirm and aren't quarantined, as this node's members
/// program found them (`cluster::reachable`).
fn affirming() -> Result<Vec<Peer>, String> {
    let mut store = Client::connect(store::SOCKET).map_err(|err| err.to_string())?;
    let states: BTreeMap<String, String> = store
        .list(&Collection::new(NAMESPACE, MEMBER_STATE))
        .map_err(|err| err.to_string())?
        .into_iter()
        .map(|state| {
            let spec = String::from_utf8_lossy(&state.spec).into_owned();
            (state.key.id, spec)
        })
        .collect();
    let documents: Vec<Document> = store
        .list(&Collection::new(NAMESPACE, MEMBER))
        .map_err(|err| err.to_string())?
        .iter()
        .filter_map(|record| Document::from_record(NAMESPACE, MEMBER, &record.spec))
        .collect();
    Ok(cluster::reachable(&states, &documents))
}

/// A client of `peer`'s api, through the cluster's carrier, which reaches
/// it as this node over a session whose certificate is the one `peer`
/// attested over (`store::carry`).
fn reach(peer: &Peer) -> Result<Client, String> {
    let mut client = Client::connect(store::member_socket(&peer.name))
        .map_err(|err| format!("reaching {} through the carrier: {err}", peer.name))?;
    client.set_timeout(Some(TIMEOUT));
    Ok(client)
}

/// A member's api, read for one held file.
struct Member {
    client: Client,
    held: Collection,
    sha256: [u8; 32],
}

impl Source for Member {
    fn read(&mut self, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::with_capacity(length as usize);
        self.client
            .read_held(&self.held, &self.sha256, offset, length, &mut |piece| {
                bytes.extend_from_slice(piece);
                Ok(())
            })
            .map_err(io::Error::other)?;
        Ok(bytes)
    }
}

/// A chunk list as the holder protocol gave it, if it's whole.
fn chunk_list(given: &ChunkList) -> Result<Chunks, String> {
    let digests = given
        .digests
        .iter()
        .map(|digest| digest.as_slice().try_into())
        .collect::<Result<Vec<[u8; 32]>, _>>()
        .map_err(|_| "a chunk's digest isn't 32 bytes")?;
    if given.size == 0 || Chunks::count(given.length, given.size) != digests.len() as u64 {
        return Err("its chunk list doesn't fit the file's length".to_owned());
    }
    Ok(Chunks {
        length: given.length,
        size: given.size,
        digests,
    })
}

/// The SHA-256 of `bytes`, which trust works out.
fn hash(bytes: &[u8]) -> io::Result<[u8; 32]> {
    Client::connect_waiting(TRUST_SOCKET, TIMEOUT)?
        .sha256(&mut &bytes[..])
        .map_err(io::Error::other)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
