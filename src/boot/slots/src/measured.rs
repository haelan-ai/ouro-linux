// SPDX-License-Identifier: MPL-2.0

//! What the firmware measured into the TPM as it booted, from the event
//! log the kernel shows in securityfs: the TCG's crypto-agile format, a
//! header event in TPM 1.2's form, then one event per measurement, each
//! with a digest per hash algorithm.

use std::fs;

/// The firmware's log of what it measured.
const LOG: &str = "/sys/kernel/security/tpm0/binary_bios_measurements";

/// The PCR the firmware measures boot applications into.
const PCR_BOOT: u32 = 4;
/// An EFI application the firmware started, such as the UKI.
const EV_EFI_BOOT_SERVICES_APPLICATION: u32 = 0x8000_0003;
/// SHA-256's TPM algorithm ID.
const SHA256: u16 = 0x000b;

/// The SHA-256 digest the firmware measured for the last application it
/// started, which is this boot's UKI: its Authenticode hash. `None` without
/// a TPM, or a log this can't read.
pub fn image() -> Option<[u8; 32]> {
    boot_application(&fs::read(LOG).ok()?)
}

fn boot_application(log: &[u8]) -> Option<[u8; 32]> {
    let mut at = Reader { log, at: 0 };

    // The header: PCR, type, a SHA-1 slot, then the Spec ID event, which
    // lists each algorithm's digest size.
    at.skip(4 + 4 + 20)?;
    let length = at.u32()? as usize;
    let header = at.bytes(length)?;
    let mut spec = Reader { log: header, at: 0 };
    spec.skip(16 + 4 + 1 + 1 + 1 + 1)?;
    let mut sizes = Vec::new();
    let algorithms = spec.u32()?;
    for _ in 0..algorithms {
        sizes.push((spec.u16()?, spec.u16()? as usize));
    }

    let mut found = None;
    while at.at < log.len() {
        let pcr = at.u32()?;
        let kind = at.u32()?;
        let mut sha256 = None;
        let digests = at.u32()?;
        for _ in 0..digests {
            let alg = at.u16()?;
            let size = sizes.iter().find(|(id, _)| *id == alg)?.1;
            let digest = at.bytes(size)?;
            if alg == SHA256 {
                sha256 = digest.try_into().ok();
            }
        }
        let length = at.u32()? as usize;
        at.skip(length)?;
        if pcr == PCR_BOOT && kind == EV_EFI_BOOT_SERVICES_APPLICATION {
            found = sha256;
        }
    }
    found
}

struct Reader<'a> {
    log: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let bytes = self.log.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(bytes)
    }

    fn skip(&mut self, n: usize) -> Option<()> {
        self.bytes(n).map(|_| ())
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.bytes(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.bytes(4)?.try_into().ok()?))
    }
}

/// `digest` as lower-case hex.
pub fn hex(digest: &[u8]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}
