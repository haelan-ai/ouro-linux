// SPDX-License-Identifier: MPL-2.0

//! Test program: tries to unseal the disk keys as any program started after
//! the lock could. init starts it, as it starts everything but the store
//! and the storage, volume and trust programs, only once it has locked
//! them, so trustd must refuse, by its table or by the TPM's lock, however
//! the PCRs are named.

use std::{
    fs::File,
    process, thread,
    time::{Duration, Instant},
};

use store::{Key, SOCKET, client::Client};

fn main() {
    let wait = Duration::from_secs(30);
    let mut store = Client::connect_waiting(SOCKET, wait)
        .unwrap_or_else(|err| fail(&format!("reaching the store: {err}")));
    // In the disk group, as the storage plugin is: it may read the disk,
    // never write it.
    let disk = "/dev/vda";
    if std::fs::File::open(disk).is_err() {
        fail(&format!("reading {disk}, as the disk group may"));
    }
    match std::fs::OpenOptions::new().write(true).open(disk) {
        Err(err) if err.raw_os_error() == Some(13) => {
            println!("unseal: the disk group reads {disk} and may not write it");
        }
        other => fail(&format!("writing {disk} got {other:?}")),
    }
    // The TPM is trustd's: ask it, as any program would.
    let mut trust = Client::connect_waiting(store::TRUST_SOCKET, Duration::from_secs(30))
        .unwrap_or_else(|err| fail(&format!("reaching trust: {err}")));
    for label in ["state", "pki"] {
        // The volume says which partition holds it.
        let key = Key::new("storage", "storage.Volume.v1.state", label);
        let deadline = Instant::now() + wait;
        let partition = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                fail(&format!(
                    "waiting for storage.Volume.v1.state/{label} to name its partition"
                ));
            }
            store.set_timeout(Some(left));
            match store.get(&key) {
                Ok(Some(volume)) => {
                    if let Some(partition) = store::Read::of(&volume.spec).get("partition") {
                        break partition.to_owned();
                    }
                }
                Ok(None) => {}
                Err(err) => fail(&format!("reading storage.Volume.v1.state/{label}: {err}")),
            }
            thread::sleep(Duration::from_millis(200).min(left));
        };
        let path = format!("/dev/{partition}");
        let sealed = File::open(&path)
            .and_then(|mut device| {
                luks::token_with(&mut device, "tpm2", &|bytes| {
                    let mut trust =
                        Client::connect(store::TRUST_SOCKET).map_err(std::io::Error::other)?;
                    trust.sha256(&mut &bytes[..]).map_err(std::io::Error::other)
                })
            })
            .ok()
            .flatten()
            .unwrap_or_else(|| fail(&format!("{path} holds no sealed key")));
        for pcrs in [&[7, tpm::LOCK_PCR][..], &[7]] {
            if trust.unseal(&sealed, pcrs, None).is_ok() {
                fail(&format!(
                    "the {label} key unsealed after the lock, naming PCRs {pcrs:?}"
                ));
            }
        }
        println!("unseal: the TPM refused the {label} partition's key after the lock");
    }
    loop {
        thread::park();
    }
}

fn fail(why: &str) -> ! {
    println!("unseal: FAILED: {why}");
    process::exit(1)
}
