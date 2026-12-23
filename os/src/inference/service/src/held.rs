// SPDX-License-Identifier: MPL-2.0

//! The files on the models partition, served to the cluster's members, so
//! a node can fetch a model from one that has it rather than from its URL.
//!
//! `inference.File.v1.state` is published `holding: yes`: each record is a
//! file named by its SHA-256. This serves them as `holder.v1.Holder` on
//! the plugin's holder socket (`store::holder_socket`), to api alone, which
//! passes it the calls of the cluster's affirming members: a file's chunk
//! list, and ranges of it. A member checks every chunk against the list,
//! and the whole file against the SHA-256 its document names, so a file
//! purged and overwritten while it is read costs that member a fetch,
//! nothing more. A file this node is fetching is served to no one: asked
//! for its chunks, it says the file is coming, so a member that wants it
//! too waits rather than fetching it from its source as well.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    sync::Arc,
    time::Duration,
};

use inference::NAMESPACE;
use platform::chunks::{CHUNK, Chunks};
use store::{
    Collection, SOCKET, TRUST_SOCKET,
    api::holder::{self, ChunkList},
    client::Client,
    server,
};

use super::{Shared, lock};

/// How many bytes each piece of a read holds.
const PIECE: usize = 1 << 20;

/// Serves the partition's files on the holder socket, to api alone.
pub fn serve(shared: Arc<Shared>) {
    let socket = store::holder_socket(NAMESPACE);
    let _ = std::fs::create_dir_all(std::path::Path::new(&socket).parent().expect("a folder"));
    let _ = std::fs::remove_file(&socket);
    let served = std::os::unix::net::UnixListener::bind(&socket)
        // api asks, as its own user; the server checks it is api.
        .and_then(|listener| {
            std::fs::set_permissions(&socket, std::os::unix::fs::PermissionsExt::from_mode(0o666))?;
            Ok(listener)
        })
        .and_then(|listener| {
            server::serve_holder(
                Holding { shared },
                listener,
                vec![platform::syscall::identity::users::API],
            )
        });
    if let Err(err) = served {
        println!("inference: serving {socket} failed: {err}");
    }
}

/// The files on the partition, by their SHA-256.
struct Holding {
    shared: Arc<Shared>,
}

impl server::Holder for Holding {
    /// Every member api passes, an affirming one: no document says yet
    /// which members a model is for. Only whole files are served, each
    /// checked against its SHA-256 before the index listed it, so no
    /// member gets bytes nothing has verified.
    fn may(&self, _: &holder::File, _: u32) -> Result<(), String> {
        Ok(())
    }

    /// The file's chunk list, worked out by trust the first time a member
    /// asks, and kept: a file's chunks never change while its SHA-256
    /// doesn't.
    fn chunks(&self, _: &Collection, sha256: [u8; 32], _: u64) -> Result<ChunkList, String> {
        if let Some(listed) = lock(&self.shared.chunks).get(&sha256) {
            return Ok(list(listed));
        }
        let (device, file) = match self.find(&sha256) {
            Ok(found) => found,
            // Fetching it: a member that wants it too waits for it, as
            // the herd does, rather than fetching it from its source.
            Err(_) if lock(&self.shared.writing).contains_key(&sha256) => {
                return Ok(ChunkList {
                    coming: "this node is fetching it".to_owned(),
                    ..ChunkList::default()
                });
            }
            // Wanted here too: in the draw for who fetches it first.
            Err(_) if lock(&self.shared.wanted).0.iter().any(|w| w.holds(&sha256)) => {
                return Ok(ChunkList {
                    weight: weight(),
                    ..ChunkList::default()
                });
            }
            Err(why) => return Err(why),
        };
        let at = |err: io::Error| format!("{device}: {err}");
        let mut partition = File::open(&device).map_err(at)?;
        partition.seek(SeekFrom::Start(file.offset)).map_err(at)?;
        let mut trust = Client::connect_waiting(TRUST_SOCKET, Duration::from_secs(5))
            .map_err(|err| format!("reaching trust: {err}"))?;
        let listed = Chunks::of(&mut partition.take(file.length), CHUNK, |bytes| {
            trust.sha256(&mut &bytes[..]).map_err(io::Error::other)
        })
        .map_err(at)?;
        let answer = list(&listed);
        lock(&self.shared.chunks).insert(sha256, listed);
        Ok(answer)
    }

    fn length(&self, _: &Collection, sha256: [u8; 32]) -> Result<u64, String> {
        Ok(self.find(&sha256)?.1.length)
    }

    fn read(
        &self,
        _: &Collection,
        sha256: [u8; 32],
        offset: u64,
        length: u64,
        emit: &mut dyn FnMut(Vec<u8>) -> bool,
    ) -> Result<(), String> {
        let _serving = Serving::start(&self.shared, sha256);
        let (device, file) = self.find(&sha256)?;
        if offset
            .checked_add(length)
            .is_none_or(|end| end > file.length)
        {
            return Err(format!(
                "{length} bytes from {offset} run past the file's {} bytes",
                file.length
            ));
        }
        let at = |err: io::Error| format!("{device}: {err}");
        let mut partition = File::open(&device).map_err(at)?;
        partition
            .seek(SeekFrom::Start(file.offset + offset))
            .map_err(at)?;
        let mut left = length;
        while left > 0 {
            let mut piece = vec![0; left.min(PIECE as u64) as usize];
            partition.read_exact(&mut piece).map_err(at)?;
            left -= piece.len() as u64;
            // The member went.
            if !emit(piece) {
                break;
            }
        }
        Ok(())
    }
}

impl Holding {
    /// The partition's device, and where on it the file named `sha256` is:
    /// only a whole file, which the index lists.
    fn find(&self, sha256: &[u8; 32]) -> Result<(String, models::Model), String> {
        let device = lock(&self.shared.wanted)
            .1
            .clone()
            .ok_or("the models partition isn't found yet")?;
        let index = {
            let _held = lock(&self.shared.disk);
            File::open(&device).and_then(|mut partition| models::read(&mut partition))
        }
        .map_err(|err| format!("{device}: {err}"))?;
        let file = index
            .find(sha256)
            .cloned()
            .ok_or("this node holds no such file")?;
        Ok((device, file))
    }
}

/// A read for a member, counted in `Shared.serving` while it lasts, so the
/// file isn't removed to make room under it.
pub(super) struct Serving<'a> {
    shared: &'a Shared,
    sha256: [u8; 32],
}

impl<'a> Serving<'a> {
    pub(super) fn start(shared: &'a Shared, sha256: [u8; 32]) -> Self {
        *lock(&shared.serving).entry(sha256).or_default() += 1;
        Self { shared, sha256 }
    }
}

impl Drop for Serving<'_> {
    fn drop(&mut self) {
        let mut serving = lock(&self.shared.serving);
        if let Some(count) = serving.get_mut(&self.sha256) {
            *count -= 1;
            if *count == 0 {
                serving.remove(&self.sha256);
            }
        }
    }
}

/// This node's weight in the herd of a file it wants (`platform::chunks::draw_straws`):
/// how fast its fastest link with a signal is, in Mb/s, as the network
/// plugin publishes it (`speed=`), so a node on a faster link draws first
/// more often; 1 when none says.
pub fn weight() -> u64 {
    let links = Client::connect(SOCKET)
        .map_err(|err| err.to_string())
        .and_then(|mut store| {
            store
                .list(&Collection::of("network.Link.v1.state"))
                .map_err(|err| err.to_string())
        })
        .unwrap_or_default();
    links
        .iter()
        .filter_map(|link| {
            let read = store::Read::of(&link.spec);
            let field = |name: &str| read.get(name).map(str::to_owned);
            if field("carrier").as_deref() != Some("1") {
                return None;
            }
            field("speed")?.parse::<u64>().ok()
        })
        .max()
        .unwrap_or(1)
        .max(1)
}

/// `chunks` as the holder protocol has it.
fn list(chunks: &Chunks) -> ChunkList {
    ChunkList {
        length: chunks.length,
        size: chunks.size,
        digests: chunks
            .digests
            .iter()
            .map(|digest| digest.to_vec())
            .collect(),
        ..ChunkList::default()
    }
}

/// The chunk lists worked out so far, by their file's SHA-256.
pub type Lists = BTreeMap<[u8; 32], Chunks>;
