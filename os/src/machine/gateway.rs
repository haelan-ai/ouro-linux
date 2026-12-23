// SPDX-License-Identifier: MPL-2.0

//! Linux supplies the hardware observations and effects behind Ouro's rules.
//!
//! This is the platform gateway. A consumer requests a feature when it
//! needs a capability such as disk access or attestation. See the matching
//! entry in Cargo.toml and follow the re-export to its implementation.
//!
//! The boot, node and state processes also belong to the platform. They
//! use this machinery to start programs, establish identity and serve
//! records. The storage controller satisfies the condition defined here.
//! The platform can wait for that condition without importing a controller.

#[path = "linux/routing.rs"]
pub mod routing;

pub mod history {
    //! What this platform keeps the protocol's history in: two NV indexes of
    //! the TPM, which only trust writes. The history itself, its chain and its
    //! segments, is the protocol's (`protocol::history`).

    /// The TPM NV index the history extends with each change's hash, an
    /// extend-only register a reboot doesn't reset, so the chain runs forward
    /// from the node's first change: in the owner's range. Orderly: kept in
    /// the TPM's RAM and saved on an orderly shutdown, so each change costs
    /// its flash nothing; after a power cut it starts from the value last
    /// saved, and [`CHECKPOINT`] bounds what that can lose.
    pub const INDEX: u32 = 0x0180_0015;

    /// The ordinary NV index extended once an hour with the newest change's
    /// hash, which names its parent's, so one extend vouches for every change
    /// before it: what survives a power cut the orderly [`INDEX`] doesn't.
    pub const CHECKPOINT: u32 = 0x0180_0016;

    /// What the history needs of this platform, handed on as the protocol
    /// gives it.
    pub use protocol::history::Platform;
}

/// This boot's ID, as the kernel gives it
/// (`/proc/sys/kernel/random/boot_id`); empty if it can't be read, which no
/// record's boot is taken to match.
pub fn boot_id() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .map(|id| id.trim().to_owned())
        .unwrap_or_default()
}

/// A condition by its namespace and name, as `Client::wait_for_condition`
/// and `Controller::conditions` name one.
pub type Condition = (&'static str, &'static str);

/// Something the platform wants of its controllers, defined here, by the
/// one who wants it: its name, and the conditions that, all holding, say it
/// is met. Its programs wait on them, and whatever produces it sets them.
pub trait Want {
    /// What the platform calls it.
    const NAME: &'static str;
    /// The conditions that, all holding, say it is met.
    const MET: &'static [Condition];
    /// What it is, in a line: also what its namespace is, the one its
    /// conditions are in (rule 1, each part describes itself).
    const DESCRIPTION: &'static str;
    /// What each of [`MET`](Self::MET) says when it holds, in its order.
    const SAYS: &'static [&'static str];
}

/// Storage: the node's own partitions tried, so the programs that read
/// them (api's keys, boot's Secure Boot update) know whether they are there.
pub struct Storage;

impl Want for Storage {
    const NAME: &'static str = "storage";
    const MET: &'static [Condition] = &[("storage", "opened")];
    const DESCRIPTION: &'static str =
        "the node's disks, partitions and volumes, and the extensions mounted from them";
    const SAYS: &'static [&'static str] =
        &["the node's own partitions were tried this boot, and those it has are open"];
}

/// A volume as the platform's programs read it, its
/// `storage.Volume.v1.state` record: only the fields they use. Whatever
/// produces storage writes these with [`Volume::lines`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Volume {
    /// Its device, opened: what a reader opens.
    pub path: String,
    /// The partition it is, by the kernel's name.
    pub partition: String,
    /// Whether it is LUKS2, which only the TPM opens.
    pub encrypted: bool,
    /// Whether it is sealed ahead for a staged Secure Boot update.
    pub ahead: bool,
}

impl Volume {
    /// Its namespace and type.
    pub const TYPE: (&'static str, &'static str) = ("storage", "storage.Volume.v1.state");

    /// Reads one from its record's spec, its YAML: none without a path.
    pub fn read(spec: &[u8]) -> Option<Volume> {
        let Some((_, yaml::Value::Map(fields))) = yaml::parse(&String::from_utf8_lossy(spec))
            .ok()
            .and_then(|mut documents| documents.pop())
        else {
            return None;
        };
        let field = |name: &str| {
            fields
                .iter()
                .find(|(key, _)| key == name)
                .and_then(|(_, value)| value.as_str())
                .map(str::to_owned)
        };
        Some(Volume {
            path: field("path")?,
            partition: field("partition").unwrap_or_default(),
            encrypted: field("encryption").as_deref() == Some("luks2"),
            ahead: field("ahead").as_deref() == Some("yes"),
        })
    }

    /// Its fields, each a name and its value, as its record holds them.
    pub fn fields(&self) -> Vec<(&'static str, String)> {
        let encryption = if self.encrypted { "luks2" } else { "none" };
        let mut fields = vec![
            ("path", self.path.clone()),
            ("partition", self.partition.clone()),
            ("encryption", encryption.to_owned()),
        ];
        if self.ahead {
            fields.push(("ahead", "yes".to_owned()));
        }
        fields
    }
}

#[cfg(test)]
mod tests {
    use super::Volume;

    #[test]
    fn a_volume_reads_back_as_written() {
        let volume = Volume {
            path: "/dev/dm-0".into(),
            partition: "vda2".into(),
            encrypted: true,
            ahead: true,
        };
        let mut spec: String = volume
            .fields()
            .into_iter()
            .map(|(name, value)| format!("{name}: {value}\n"))
            .collect();
        spec.push_str("uuid: u\nsource: s\n");
        assert_eq!(Volume::read(spec.as_bytes()), Some(volume));
    }
}

// The doors the layers above use: for each inner crate they reach, the
// items they name, and nothing else.

/// What cluster members hold and how they share it: a file's chunk list under its digest, which chunks a member holds, the herd order, and a plan that spreads one fetch over several members.
#[cfg(feature = "chunks")]
pub mod chunks {
    pub use ::chunks::{CHUNK, Chunks, draw_straws};
}

/// The Linux syscalls our programs need that std does not offer: mounts, netlink sockets, starting a child with no signals blocked, waiting for any child, power-off, signals.
#[cfg(all(feature = "syscall", target_os = "linux"))]
pub mod syscall {
    pub use ::syscall::{
        Result, block, clock, crypto, dm, fs, identity, inotify, netlink, process, signal, socket,
    };
}

/// Verifies what a node attests: its TPM's signed quote, and the firmware's and IMA's logs replayed to the quoted PCRs.
#[cfg(feature = "attest")]
pub mod attest {
    pub use ::attest::{
        Evidence, Signed, Verified, authenticated_contents, replay, sha256, unexpected, verify,
        verify_config, verify_ecdsa, verify_issued, verify_release, verify_release_rooted,
        verify_signed, verify_signed_rooted, verify_stamp, vouch,
    };
}

/// The node's PKI as it is kept: its CA, the API's server certificate, and the admin's client credentials, as PEM sections in one text.
#[cfg(feature = "pki")]
pub mod pki {
    pub use ::pki::{
        ALL, ANCHORS, ANCHORS_SIZE, Anchors, Class, Credentials, Node, PERMISSIONS_OID,
        SERVER_NAME, code, der, key_info, may, name, permissions, signed, signer_permissions,
        valid, validity,
    };
}

/// A plugin's declaration: what it runs, as whom, and what it may do, as init reads it from the signed image.
#[cfg(feature = "plugin")]
pub mod plugin {
    pub use ::plugin::{
        DIR, Declaration, FILE, Inventory, Mounts, ROLE, cpus, inventory, jobs, kernel, named,
        reading, satisfied, size, status,
    };
}

/// Releases: the manifest the release key signs, and what an image's release hash covers.
#[cfg(feature = "release")]
pub mod release {
    pub use ::release::{
        EXTENSION_ALIGNMENT, Extension, File, Image, Manifest, Marker, Pin, Shown, Stamp, anchors,
        archive, authenticode, certificate, der, entries, extension, file, files, hash, hex,
        layout, pem, pins, public_key, secureboot, serial, stamp_place, stamp_place_built,
        unbase64, unstamped,
    };
}

/// A TPM 2.0 client: the few commands that seal a secret to PCR values and unseal it, marshalled by hand.
#[cfg(feature = "tpm")]
pub mod tpm {
    pub use ::tpm::{DEVICE, LOCK_PCR};
}

/// Programs' logs as the node keeps them: one record per line a program wrote, in a bounded file per program under /run/node/log.
#[cfg(feature = "journal")]
pub mod journal {
    pub use ::journal::{Entry, KERNEL, Stream};
}

/// A driver set's devices and faults, as the data it ships beside its modules: what init makes and gives, and the fault lines the kernel plugin makes records of.
#[cfg(feature = "drivers")]
pub mod drivers {
    pub use ::drivers::{
        Devices, PATH,
        fault::{
            Code, Fault, Line, Matched, Step, Stored, Tally, crash_of, fits, id, reconcile, tally,
        },
        parse,
    };
}

/// Which disk the node booted from, by what the firmware and the kernel say, and whether a partition is on it.
#[cfg(feature = "disk")]
pub mod disk {
    pub use ::disk::{BLOCK, disk_of, name, resolved};
}

/// Drawing a text screen: lines cut or padded to the width, and keys read from a terminal's bytes.
#[cfg(feature = "screen")]
pub mod screen {
    pub use ::screen::{Input, Key, Line, Printable, Style, fit, frame, keys, printable, spread};
}
