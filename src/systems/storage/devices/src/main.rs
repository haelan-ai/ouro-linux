// SPDX-License-Identifier: MPL-2.0

//! The storage plugin.
//!
//! Publishes each disk the machine has as a `storage.Disk.v1.state`
//! record, named after its kernel device, such as `vda`. It reads them
//! from `/sys/block` at start, and again whenever the kernel reports a
//! block device added, removed or changed, such as a disk that grew.
//!
//! A spec is `key=value` lines, the way the kernel's own uevents are
//! written. A disk is named the ways Linux users know it: its path under
//! `/dev`, and udev's names that don't change between boots, from
//! `/dev/disk/by-id` and `/dev/disk/by-path`:
//!
//! ```text
//! path=/dev/vda
//! bus=virtio
//! serial=test-disk
//! by-id=virtio-test-disk
//! by-path=platform-a003e00.virtio_mmio
//! readonly=0
//! removable=0
//! rotational=1
//! size=268435456
//! ```
//!
//! `model`, `serial` and `wwid` appear when the disk reports them. Each
//! `by-id` and `by-path` name is also a link under `/dev/disk`, as udev
//! makes them, such as `/dev/disk/by-id/virtio-test-disk -> ../../vda`, so
//! tools such as `mount` find a disk by a name that doesn't change.

use std::{
    collections::BTreeMap,
    error::Error,
    fs, io,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    thread,
};

mod probe;

use config::schema::Name;
use controller::{Controller, Trigger};
use platform::syscall::netlink::Netlink;
use store::{Collection, Key, SOCKET, client::Client};

const NAMESPACE: &str = "storage";
const DISK_STATE: &str = "storage.Disk.v1.state";
const PARTITION_STATE: &str = "storage.Partition.v1.state";

/// Where the kernel lists block devices.
const SYS_BLOCK: &str = "/sys/block";

/// Where the disks' stable names go as links, as udev puts them: the one
/// path the plugin writes outside `/run/node`, since `/dev` is the
/// kernel's devtmpfs, not the read-only root.
const DEV_DISK: &str = "/dev/disk";

/// sysfs gives sizes in 512-byte sectors, whatever the disk's own.
const SECTOR: u64 = 512;

struct Storage;

impl Controller for Storage {
    fn name(&self) -> &str {
        "devices"
    }

    fn inputs(&self) -> Vec<Collection> {
        Vec::new()
    }

    /// Its observed state's fields, each a fact or a measurement.
    fn described(&self) -> Vec<(Collection, String)> {
        vec![
            (
                Collection::new(NAMESPACE, DISK_STATE),
                DISKS.published(&[(config::schema::About::Line, "Disks")], DISK_MARKS),
            ),
            (
                Collection::new(NAMESPACE, PARTITION_STATE),
                PARTITIONS.published(&[], PARTITION_MARKS),
            ),
            (
                Collection::new(NAMESPACE, &config::prerequisite::r#type(NAMESPACE)),
                config::prerequisite::DESCRIBED.published(&[], config::prerequisite::MARKS),
            ),
        ]
    }

    /// Runs again on each of the kernel's events about block devices.
    fn start(&mut self, trigger: Trigger) {
        thread::spawn(move || {
            let socket = match Netlink::uevents() {
                Ok(socket) => socket,
                Err(err) => {
                    println!("devices: listening for the kernel's device events failed: {err}");
                    return;
                }
            };
            let mut buf = vec![0; 8 << 10];
            while let Ok(len) = socket.receive(&mut buf) {
                let block = buf[..len]
                    .split(|&b| b == 0)
                    .any(|field| field == b"SUBSYSTEM=block");
                if block && !trigger.pull() {
                    return;
                }
            }
        });
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        let disks = disks()?;
        let partitions = partitions()?;
        publish(store, DISK_STATE, &disks)?;
        publish(store, PARTITION_STATE, &partitions)?;
        let disk = install_disk(&disks);
        publish(
            store,
            &config::prerequisite::r#type(NAMESPACE),
            &[("install-disk".to_owned(), disk)],
        )?;
        let devices: Vec<(String, store::Written)> = disks.into_iter().chain(partitions).collect();
        link(&devices)?;
        // Every block device the kernel had has been read: what volumes
        // waits on before it decides a partition isn't coming. One that
        // shows up later is read as it does, all the same.
        STORAGE.describe(store, &[SCANNED])?;
        // What it read: every disk and partition, as published.
        let read = [DISK_STATE, PARTITION_STATE].map(|r#type| format!("{NAMESPACE}/{type}/*"));
        store.set_condition_from(NAMESPACE, SCANNED.name(), true, "", &read)?;
        Ok(())
    }
}

/// The `install-disk` prerequisite (`config::prerequisite`): a whole disk of
/// at least the board's least size (`/etc/board`) to install a node on, the
/// one it booted from among them, as a node in install mode installs on its
/// own; a warning when every one holds a node already, which installing
/// erases. On a node booted from a disk that holds a node, it's installed,
/// and so holds.
fn install_disk(disks: &[(String, store::Written)]) -> store::Written {
    let least = fs::read_to_string("/etc/board")
        .ok()
        .and_then(|text| layout::board::Board::parse(&text).ok())
        .map_or(0, |board| board.layout.least());
    let boot = platform::disk::resolved().flatten();
    let description = format!("a whole disk of at least {} MiB to install on", least >> 20);
    let spec = |holds: bool, why: Option<String>| {
        config::prerequisite::spec(holds, true, &description, why.as_deref(), "kernel")
    };
    if let Some(boot) = &boot
        && layout::holds_node(&Path::new("/dev").join(boot))
    {
        return spec(true, Some(format!("the node is installed on {boot}")));
    }
    let size = |spec: &store::Written| {
        spec.fields()
            .into_iter()
            .find_map(|(name, value)| (name == "size").then(|| value.parse::<u64>().ok())?)
            .unwrap_or(0)
    };
    let fits: Vec<&String> = disks
        .iter()
        .filter(|(_, spec)| size(spec) >= least)
        .map(|(name, _)| name)
        .collect();
    match fits.as_slice() {
        [] => spec(false, Some(format!("no disk holds {} MiB", least >> 20))),
        [first, ..]
            if fits
                .iter()
                .all(|d| layout::holds_node(&Path::new("/dev").join(d))) =>
        {
            spec(
                true,
                Some(format!(
                    "{first} holds a node already: installing on it erases it"
                )),
            )
        }
        _ => spec(true, None),
    }
}

/// Every disk in `/sys/block`, by name, with its spec, in name order.
/// Devices with no hardware behind them, such as loop and RAM devices, have
/// no `device` link and are left out.
fn disks() -> io::Result<Vec<(String, store::Written)>> {
    let mut disks = Vec::new();
    for entry in fs::read_dir(SYS_BLOCK)? {
        let path = entry?.path();
        if !path.join("device").exists() {
            continue;
        }
        let name = path
            .file_name()
            .expect("read_dir gives named entries")
            .to_string_lossy()
            .into_owned();
        disks.push((name, spec(&path)?));
    }
    disks.sort();
    Ok(disks)
}

/// Makes the published `r#type` records exactly `observed`.
fn publish(
    store: &mut Client,
    r#type: &str,
    observed: &[(String, store::Written)],
) -> Result<(), Box<dyn Error>> {
    for (name, spec) in observed {
        let key = Key::new(NAMESPACE, r#type, name);
        match store.get(&key)? {
            None => drop(store.create(key, spec.clone())?),
            Some(published) if published.spec != spec.to_bytes() => {
                drop(store.update(&key, published.version, spec.clone())?);
            }
            Some(_) => {}
        }
    }
    for published in store.list(&Collection::new(NAMESPACE, r#type))? {
        if !observed.iter().any(|(name, _)| *name == published.key.id) {
            store.delete(&published.key, published.version)?;
        }
    }
    Ok(())
}

/// The `/dev/disk` directories udev keeps, each with the spec field its
/// names come from.
const LINKS: [(&str, &str); 6] = [
    ("by-id", "by-id"),
    ("by-path", "by-path"),
    ("by-partuuid", "partuuid"),
    ("by-partlabel", "partlabel"),
    ("by-uuid", "uuid"),
    ("by-label", "label"),
];

/// Makes each `/dev/disk` directory hold exactly a link for each of the
/// devices' names, such as `/dev/disk/by-id/virtio-test-disk -> ../../vda`
/// or `/dev/disk/by-label/STATE -> ../../vda2`, as udev does.
fn link(devices: &[(String, store::Written)]) -> io::Result<()> {
    for (kind, field) in LINKS {
        let wanted: BTreeMap<String, PathBuf> = devices
            .iter()
            .flat_map(|(device, spec)| {
                spec.fields()
                    .into_iter()
                    .filter(|(name, _)| name == field)
                    .map(move |(_, name)| (name, Path::new("../..").join(device)))
            })
            .collect();

        let dir = Path::new(DEV_DISK).join(kind);
        fs::create_dir_all(&dir)?;
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let current = fs::read_link(entry.path()).ok();
            if current.as_ref() != name.to_str().and_then(|n| wanted.get(n)) {
                fs::remove_file(entry.path())?;
            }
        }
        for (name, target) in &wanted {
            let path = dir.join(name);
            if fs::symlink_metadata(&path).is_err() {
                symlink(target, &path)?;
            }
        }
    }
    Ok(())
}

/// Every partition of every disk, by name, such as `vda1`, with its spec,
/// in name order:
///
/// ```text
/// path=/dev/vda2
/// disk=vda
/// number=2
/// start=9437184
/// size=57630208
/// partuuid=9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d
/// partlabel=state
/// parttype=0fc63daf-8483-4772-8e79-3d69d8477de4
/// filesystem=ext4
/// uuid=0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d
/// label=STATE
/// ```
///
/// `start` and `size` are in bytes. The partition table's fields appear
/// for a GPT, and the filesystem's when there's one this knows.
fn partitions() -> io::Result<Vec<(String, store::Written)>> {
    let mut partitions = Vec::new();
    for disk in fs::read_dir(SYS_BLOCK)? {
        let disk = disk?.path();
        if !disk.join("device").exists() {
            continue;
        }
        let disk_name = disk
            .file_name()
            .expect("named")
            .to_string_lossy()
            .into_owned();
        let block = read_number(&disk.join("queue/logical_block_size")).unwrap_or(SECTOR);
        let table = probe::gpt(&Path::new("/dev").join(&disk_name), block);

        for entry in fs::read_dir(&disk)? {
            let dir = entry?.path();
            let Some(number) = read_number(&dir.join("partition")) else {
                continue;
            };
            let name = dir
                .file_name()
                .expect("named")
                .to_string_lossy()
                .into_owned();
            let device = Path::new("/dev").join(&name);
            let mut lines = vec![
                (
                    config::field!(PARTITIONS, "path"),
                    device.display().to_string(),
                ),
                (config::field!(PARTITIONS, "disk"), disk_name.clone()),
                (config::field!(PARTITIONS, "number"), number.to_string()),
            ];
            if let Some(start) = read_number(&dir.join("start")) {
                lines.push((
                    config::field!(PARTITIONS, "start"),
                    (start * SECTOR).to_string(),
                ));
            }
            if let Some(sectors) = read_number(&dir.join("size")) {
                lines.push((
                    config::field!(PARTITIONS, "size"),
                    (sectors * SECTOR).to_string(),
                ));
            }
            if let Some(entry) = table
                .as_ref()
                .and_then(|t| t.partitions.iter().find(|e| u64::from(e.number) == number))
            {
                lines.push((
                    config::field!(PARTITIONS, "partuuid"),
                    entry.uuid.to_string(),
                ));
                if !entry.name.is_empty() {
                    lines.push((config::field!(PARTITIONS, "partlabel"), entry.name.clone()));
                }
                lines.push((
                    config::field!(PARTITIONS, "parttype"),
                    entry.kind.to_string(),
                ));
            }
            lines.extend(filesystem(
                &device,
                [
                    config::field!(PARTITIONS, "filesystem"),
                    config::field!(PARTITIONS, "uuid"),
                    config::field!(PARTITIONS, "label"),
                ],
            ));
            partitions.push((name, PARTITIONS.write(&lines, KERNEL)));
        }
    }
    partitions.sort();
    Ok(partitions)
}

/// The spec lines for the filesystem at the start of `device`, if any.
fn filesystem(device: &Path, [kind, uuid, label]: [Name; 3]) -> Vec<(Name, String)> {
    let Some(found) = probe::filesystem(device) else {
        return Vec::new();
    };
    let mut lines = vec![(kind, found.kind.to_string())];
    lines.extend(found.uuid.map(|found| (uuid, found.to_string())));
    lines.extend(found.label.map(|found| (label, found.to_string())));
    lines
}

fn read_number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// A disk's spec, from its directory in `/sys/block`.
fn spec(dir: &Path) -> io::Result<store::Written> {
    let read = |file: &str| fs::read_to_string(dir.join(file)).map(|s| s.trim().to_owned());
    let name = dir
        .file_name()
        .expect("a named directory")
        .to_string_lossy();

    let sectors: u64 = read("size")?
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "size is not a number"))?;
    let bus = fs::read_link(dir.join("device/subsystem"))
        .ok()
        .and_then(|link| Some(link.file_name()?.to_string_lossy().into_owned()));
    let model = read("device/model").ok().filter(|m| !m.is_empty());
    let serial = read("serial")
        .or_else(|_| read("device/serial"))
        .ok()
        .filter(|s| !s.is_empty());
    let wwid = read("wwid")
        .or_else(|_| read("device/wwid"))
        .ok()
        .filter(|w| !w.is_empty());

    let mut lines = vec![(config::field!(DISKS, "path"), format!("/dev/{name}"))];
    let mut field = |key: Name, value: &Option<String>| {
        if let Some(value) = value {
            lines.push((key, value.clone()));
        }
    };
    field(config::field!(DISKS, "bus"), &bus);
    field(config::field!(DISKS, "model"), &model);
    field(config::field!(DISKS, "serial"), &serial);
    field(config::field!(DISKS, "wwid"), &wwid);
    for id in by_id(
        bus.as_deref(),
        model.as_deref(),
        serial.as_deref(),
        wwid.as_deref(),
    ) {
        lines.push((config::field!(DISKS, "by-id"), id));
    }
    if let Some(path) = by_path(dir) {
        lines.push((config::field!(DISKS, "by-path"), path));
    }
    // A partition table, or else a filesystem on the whole disk.
    let device = Path::new("/dev").join(name.as_ref());
    let block = read_number(&dir.join("queue/logical_block_size")).unwrap_or(SECTOR);
    match probe::gpt(&device, block) {
        Some(table) => {
            lines.push((config::field!(DISKS, "table"), "gpt".to_owned()));
            lines.push((config::field!(DISKS, "ptuuid"), table.uuid.to_string()));
        }
        None => lines.extend(filesystem(
            &device,
            [
                config::field!(DISKS, "filesystem"),
                config::field!(DISKS, "uuid"),
                config::field!(DISKS, "label"),
            ],
        )),
    }
    lines.push((config::field!(DISKS, "readonly"), read("ro")?));
    lines.push((config::field!(DISKS, "removable"), read("removable")?));
    if let Ok(rotational) = read("queue/rotational") {
        lines.push((config::field!(DISKS, "rotational"), rotational));
    }
    lines.push((
        config::field!(DISKS, "size"),
        (sectors * SECTOR).to_string(),
    ));
    Ok(DISKS.write(&lines, KERNEL))
}

/// The disk's names that don't change between boots, as udev writes them
/// under `/dev/disk/by-id`: `virtio-<serial>`, `nvme-<model>_<serial>`,
/// and from a world-wide ID, `nvme-eui.<id>` or `wwn-0x<id>`.
fn by_id(
    bus: Option<&str>,
    model: Option<&str>,
    serial: Option<&str>,
    wwid: Option<&str>,
) -> Vec<String> {
    let mut ids = Vec::new();
    match (bus, model, serial) {
        (Some("virtio"), _, Some(serial)) => ids.push(format!("virtio-{}", udev(serial))),
        (Some("nvme"), Some(model), Some(serial)) => {
            ids.push(format!("nvme-{}_{}", udev(model), udev(serial)));
        }
        _ => {}
    }
    if let Some(wwid) = wwid {
        if let Some(naa) = wwid.strip_prefix("naa.") {
            ids.push(format!("wwn-0x{}", naa.to_ascii_lowercase()));
        } else if bus == Some("nvme") && wwid.starts_with("eui.") {
            ids.push(format!("nvme-{wwid}"));
        }
    }
    ids
}

/// Text as udev writes it in a name: spaces, inside or between words,
/// become one `_` each run, with none at the ends.
fn udev(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join("_")
}

/// Where the disk is plugged in, as udev writes it under
/// `/dev/disk/by-path`: the controller it hangs off, such as
/// `pci-0000:00:04.0` or `platform-a003e00.virtio_mmio`, with
/// `-nvme-<namespace>` for an NVMe namespace. It is stable as long as the
/// disk stays in the same slot.
fn by_path(dir: &Path) -> Option<String> {
    let device = fs::canonicalize(dir.join("device")).ok()?;
    let parts: Vec<String> = device
        .strip_prefix("/sys/devices")
        .ok()?
        .iter()
        .map(|part| part.to_string_lossy().into_owned())
        .collect();
    let pci = parts.iter().rev().find(|part| is_pci_address(part));
    let mut path = match (pci, parts.first().map(String::as_str)) {
        (Some(address), _) => format!("pci-{address}"),
        (None, Some("platform")) => format!("platform-{}", parts.get(1)?),
        _ => return None,
    };
    if let Ok(namespace) = fs::read_to_string(dir.join("nsid")) {
        path.push_str(&format!("-nvme-{}", namespace.trim()));
    }
    Some(path)
}

/// Whether `text` is a PCI address, such as `0000:00:04.0`.
fn is_pci_address(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 12
        && b[4] == b':'
        && b[7] == b':'
        && b[10] == b'.'
        && text
            .split([':', '.'])
            .all(|part| part.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn main() {
    controller::run(Storage, Path::new(SOCKET))
}

/// `storage.Disk.v1.state`'s fields: what a disk is, all facts.
/// What of a disk an anonymized export may carry: its numbers and flags,
/// and stand-ins for its names.
const DISK_MARKS: &[(&str, config::schema::Mark, &str)] = {
    use config::schema::Mark;
    &[
        ("path", Mark::Shareable, "stand-in path"),
        ("serial", Mark::Shareable, "stand-in serial"),
        ("wwid", Mark::Shareable, "stand-in serial"),
        ("by-id", Mark::Shareable, "stand-in path"),
        ("by-path", Mark::Shareable, "stand-in path"),
        ("readonly", Mark::Shareable, "yes"),
        ("removable", Mark::Shareable, "yes"),
        ("rotational", Mark::Shareable, "yes"),
        ("size", Mark::Shareable, "yes"),
        // How a console shows a disk, on its line.
        ("model", Mark::Shown, "yes"),
        ("size", Mark::Shown, "yes"),
        ("size", Mark::Unit, "bytes"),
    ]
};

/// What of a partition an anonymized export may carry.
const PARTITION_MARKS: &[(&str, config::schema::Mark, &str)] = {
    use config::schema::Mark;
    &[
        ("path", Mark::Shareable, "stand-in path"),
        ("disk", Mark::Shareable, "stand-in path"),
        ("number", Mark::Shareable, "yes"),
        ("start", Mark::Shareable, "yes"),
        ("size", Mark::Shareable, "yes"),
        ("partuuid", Mark::Shareable, "stand-in id"),
        ("uuid", Mark::Shareable, "stand-in id"),
    ]
};

const DISK: &[config::schema::Observed] = {
    use config::schema::{Nature::Fact, Observed, Shape};
    const fn field(name: &'static str, shape: Shape, description: &'static str) -> Observed {
        Observed {
            name,
            shape,
            nature: Fact,
            description,
        }
    }
    &[
        field("path", Shape::Text, "its device under /dev"),
        field(
            "bus",
            Shape::Text,
            "the bus it is on, such as virtio or nvme",
        ),
        field("model", Shape::Text, "its model, when it reports one"),
        field(
            "serial",
            Shape::Text,
            "its serial number, when it reports one",
        ),
        field(
            "wwid",
            Shape::Text,
            "its world-wide identifier, when it reports one",
        ),
        field(
            "by-id",
            Shape::List(&Shape::Text),
            "each of its udev by-id names, a link under /dev/disk/by-id",
        ),
        field(
            "by-path",
            Shape::Text,
            "its udev by-path name, a link under /dev/disk/by-path",
        ),
        field(
            "readonly",
            Shape::Integer { min: 0, max: 1 },
            "1 if it can't be written",
        ),
        field(
            "removable",
            Shape::Integer { min: 0, max: 1 },
            "1 if its medium can be taken out",
        ),
        field(
            "rotational",
            Shape::Integer { min: 0, max: 1 },
            "1 for a spinning disk",
        ),
        field(
            "table",
            Shape::Text,
            "its partition table, gpt, when it has one",
        ),
        field("ptuuid", Shape::Text, "its partition table's UUID"),
        field(
            "filesystem",
            Shape::Text,
            "the filesystem on the whole disk, when it has no partition table",
        ),
        field("uuid", Shape::Text, "that filesystem's UUID"),
        field("label", Shape::Text, "that filesystem's label"),
        field(
            "size",
            Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            "its size, in bytes",
        ),
    ]
};

/// A disk, described.
const DISKS: config::schema::Described = config::schema::Described::new(
    DISK_STATE,
    "a disk the kernel has, by the names Linux users know it",
    DISK,
);

/// A partition, described.
const PARTITIONS: config::schema::Described = config::schema::Described::new(
    PARTITION_STATE,
    "a partition on a disk, and the filesystem it holds, by blkid's names",
    PARTITION,
);

/// What caused what the kernel has on its own.
const KERNEL: &str = "kernel";

/// `storage.Partition.v1.state`'s fields: what a partition is, all facts.
const PARTITION: &[config::schema::Observed] = {
    use config::schema::{Nature::Fact, Observed, Shape};
    const fn field(name: &'static str, shape: Shape, description: &'static str) -> Observed {
        Observed {
            name,
            shape,
            nature: Fact,
            description,
        }
    }
    &[
        field("path", Shape::Text, "its device under /dev"),
        field("disk", Shape::Text, "the disk it is on"),
        field(
            "number",
            Shape::Integer { min: 1, max: 128 },
            "its number in the partition table",
        ),
        field(
            "start",
            Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            "where it starts on the disk, in bytes",
        ),
        field(
            "size",
            Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            "its size, in bytes",
        ),
        field("partuuid", Shape::Text, "its GPT partition UUID"),
        field("partlabel", Shape::Text, "its GPT label, such as state"),
        field("parttype", Shape::Text, "its GPT type"),
        field(
            "filesystem",
            Shape::Text,
            "the filesystem on it, as blkid names it",
        ),
        field("uuid", Shape::Text, "the filesystem's UUID"),
        field("label", Shape::Text, "the filesystem's label"),
    ]
};

/// The storage namespace, described as the platform wants it: every
/// writer in it names the same.
const STORAGE: config::schema::Namespace = config::schema::Namespace::new(
    NAMESPACE,
    <platform::Storage as platform::Want>::DESCRIPTION,
);

/// Whether every block device was read.
const SCANNED: config::schema::Condition = config::schema::Condition::new(
    "scanned",
    "every block device the kernel had was read once, its disks and partitions published",
);

#[cfg(test)]
mod tests {
    use super::*;

    /// An NVMe disk has two by-id names, its model and serial's and its
    /// EUI's, as the Jetson's WD_BLACK did: its record holds both, a list,
    /// and the disk's description takes it.
    #[test]
    fn a_disk_with_two_ids_holds_both() {
        let ids = by_id(
            Some("nvme"),
            Some("WD_BLACK SN7100 2TB"),
            Some("25372E800590"),
            Some("eui.e8238fa6bf530001001b448b42360409"),
        );
        assert_eq!(
            ids,
            [
                "nvme-WD_BLACK_SN7100_2TB_25372E800590",
                "nvme-eui.e8238fa6bf530001001b448b42360409",
            ]
        );
        let mut lines = vec![(config::field!(DISKS, "path"), "/dev/nvme0n1".to_owned())];
        lines.extend(
            ids.iter()
                .map(|id| (config::field!(DISKS, "by-id"), id.clone())),
        );
        lines.push((config::field!(DISKS, "size"), "2000398934016".to_owned()));
        let read = store::Read::of(&DISKS.write(&lines, "kernel").to_bytes());
        assert_eq!(read.all("by-id").collect::<Vec<_>>(), ids);
        let schema = config::yaml::parse(&DISKS.published(&[], &[]))
            .unwrap()
            .remove(0)
            .1;
        let values = config::yaml::Value::Map(
            read.values
                .into_iter()
                .filter(|(name, _)| name != "source")
                .collect(),
        );
        config::yaml::shape::check_published(&values, &schema, "storage.Disk.v1.state", &[])
            .unwrap();
    }
}
