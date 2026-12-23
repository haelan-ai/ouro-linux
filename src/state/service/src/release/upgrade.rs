// SPDX-License-Identifier: MPL-2.0

//! An upgrade uses a private directory until the entire transfer is
//! ready. Publication gives the boot program one complete release with a
//! transfer ID. Boot verifies it before writing the idle slot.

use std::path::Path;

use store::server;

use super::Incoming;

const STAGING: &str = "/run/node/stage/boot";

pub(crate) struct Staging;

/// Only this receiver can publish an upgrade. The transfer owns the
/// private directory until every file is written and closed.
struct Upgrade {
    incoming: Incoming,
    transfer: store::upload::Incoming,
}

impl server::Upgrade for Staging {
    fn begin(
        &self,
        release: server::Release,
    ) -> Result<Box<dyn server::Receiving<store::upload::Published>>, String> {
        let size = release.size;
        let transfer = store::upload::Incoming::begin(Path::new(STAGING))?;
        let incoming = Incoming::begin(transfer.dir(), release)?;
        println!(
            "state: receiving an upgrade of {size} bytes for transfer {}",
            transfer.transfer()
        );
        Ok(Box::new(Upgrade { incoming, transfer }))
    }
}

impl server::Receiving<store::upload::Published> for Upgrade {
    fn write(&mut self, chunk: &[u8]) -> Result<(), String> {
        self.incoming.write(chunk)
    }

    fn extension(&mut self, name: &str, size: u64) -> Result<(), String> {
        self.incoming.extension(name, size)
    }

    fn finish(self: Box<Self>) -> Result<store::upload::Published, String> {
        let Upgrade { incoming, transfer } = *self;
        incoming.finish()?;
        let published = transfer.publish()?;
        println!(
            "state: the upgrade is staged for the boot plugin, transfer {}",
            published.transfer()
        );
        Ok(published)
    }
}
