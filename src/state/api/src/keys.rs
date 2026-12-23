// SPDX-License-Identifier: MPL-2.0

//! What apid serves with: the node's identity, its server certificate and
//! key, which an installer put on the partition labeled `pki` (the node
//! CA signed the certificate); and whom it lets in, the organization's
//! access CA, which it reads from the trust anchors stamped into the image
//! it booted (`pki::ANCHORS`). A node has no CA of its own: see the `pki`
//! library and the Key ceremony.

use std::{
    fs::File,
    io::Read,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use pki::{Anchors, Node};
use platform::Volume;
use store::{Key, SOCKET, client::Client};

/// How much of the partition the PKI may take; it is far smaller.
const SIZE: usize = 64 << 10;

/// How long to wait for the storage plugin to publish the partition.
const WAIT: Duration = Duration::from_secs(30);

/// The node's identity, from the `pki` partition.
pub fn load() -> Result<Node, String> {
    let device = partition()?;
    let mut kept = vec![0; SIZE];
    File::open(&device)
        .and_then(|mut file| file.read_exact(&mut kept))
        .map_err(|err| format!("reading {}: {err}", device.display()))?;
    Node::read(&kept).map_err(|why| {
        format!("the pki partition holds no identity ({why}): the node wasn't installed with one")
    })
}

/// The trust anchors stamped into the image this node booted.
pub fn anchors() -> Result<Anchors, String> {
    let bytes =
        std::fs::read(pki::ANCHORS).map_err(|err| format!("reading {}: {err}", pki::ANCHORS))?;
    Anchors::read(&bytes).map_err(|why| {
        format!("this image wasn't stamped with an organization's trust anchors ({why})")
    })
}

/// The `pki` partition's device, once the volume plugin has opened it,
/// which dm-crypt decrypts.
fn partition() -> Result<PathBuf, String> {
    // Decided once volumes has tried every partition (`storage/opened`), or
    // at the wait's end, a backstop.
    for (namespace, name) in <platform::Storage as platform::Want>::MET {
        if let Ok(watcher) = Client::connect(SOCKET) {
            watcher.wait_for_condition(namespace, name, WAIT);
        }
    }
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        if let Ok(mut store) = Client::connect(SOCKET)
            && let Ok(Some(record)) = store.get(&Key::new(Volume::TYPE.0, Volume::TYPE.1, "pki"))
            && let Some(volume) = Volume::read(&record.spec)
        {
            return Ok(PathBuf::from(volume.path));
        }
        if Instant::now() >= deadline {
            return Err("the pki partition was never opened".to_owned());
        }
        thread::sleep(Duration::from_millis(100));
    }
}
