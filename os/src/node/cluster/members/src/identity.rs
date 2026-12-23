// SPDX-License-Identifier: MPL-2.0

//! This node's credentials as a client of other nodes, for the cluster's
//! programs: the members program, which asks members to attest, and the
//! holdings program, which fetches files from them.

use std::{fs::File, io::Read};

use platform::Volume;
use store::{Key, SOCKET, client::Client};

/// How much of the `pki` partition the node's identity may take.
const PKI_SIZE: usize = 64 << 10;

/// This node's credentials as a client of other nodes: the certificate
/// and key the installer put on the `pki` partition, and the node CA its
/// image was stamped with, to know them by.
pub fn credentials() -> Result<pki::Credentials, String> {
    let anchors = std::fs::read(pki::ANCHORS)
        .ok()
        .ok_or_else(|| format!("reading {} failed", pki::ANCHORS))
        .and_then(|bytes| {
            pki::Anchors::read(&bytes).map_err(|why| {
                format!("this image wasn't stamped with an organization's anchors ({why})")
            })
        })?;
    let ca = anchors
        .node
        .ok_or("this image's anchors name no node CA, so it can't know other nodes")?;
    let device = Client::connect(SOCKET)
        .map_err(|err| err.to_string())?
        .get(&Key::new(Volume::TYPE.0, Volume::TYPE.1, "pki"))
        .map_err(|err| err.to_string())?
        .and_then(|record| Some(Volume::read(&record.spec)?.path))
        .ok_or("the pki partition isn't open")?;
    let mut kept = vec![0; PKI_SIZE];
    File::open(&device)
        .and_then(|mut file| file.read_exact(&mut kept))
        .map_err(|err| format!("reading {device}: {err}"))?;
    let node = pki::Node::read(&kept)
        .map_err(|why| format!("the pki partition holds no identity ({why})"))?;
    Ok(pki::Credentials {
        ca,
        certificate: node.server,
        key: node.server_key,
    })
}
