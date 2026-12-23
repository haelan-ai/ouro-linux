// SPDX-License-Identifier: MPL-2.0

//! `storage.Map.v1.action`: a region of a partition this plugin gives a program
//! in the clear (today `models`, the inference plugin's), read through
//! dm-verity, as an extension is: the region's own device, then dm-verity
//! over it with its tree on the same partition, both read-only, handed to
//! whoever the partition is handed to, read-only. The asker says the
//! region, where its tree is, and the root it must come to; every block
//! read from the device is checked against that root, on every read, and
//! one that isn't fails to read. The answer, `storage.Map.v1.result/<id>`,
//! says the device. A region mapped already, to the same root, gives the
//! same device; mappings last until the node restarts.

use std::{
    collections::BTreeMap,
    error::Error,
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use config::schema::{Described, Field, Nature, Observed, Shape};
use store::{Collection, Event, Key, client::Client};
use volumes::extension::Region;

const NAMESPACE: &str = "storage";
pub const MAP: &str = "storage.Map.v1.action";
/// How long the store keeps a mapping's ask and its answer.
const LIFETIME: Duration = Duration::from_secs(60 * 60);
const COUNT: Shape = Shape::Integer {
    min: 0,
    max: i64::MAX,
};
static SHAPE: Shape = Shape::Map(&[
    Field {
        name: "partition",
        shape: Shape::Text,
        required: true,
        description: "the label of the partition, one this plugin gives a program in the clear, such as models",
    },
    Field {
        name: "offset",
        shape: COUNT,
        required: true,
        description: "where the region's data starts on the partition, in bytes, on a whole 4 KiB block",
    },
    Field {
        name: "length",
        shape: COUNT,
        required: true,
        description: "how many bytes of data it is; a partial last block is read whole",
    },
    Field {
        name: "tree",
        shape: COUNT,
        required: true,
        description: "where its dm-verity tree starts on the partition, superblock first, in bytes, on a whole 4 KiB block",
    },
    Field {
        name: "root",
        shape: Shape::Text,
        required: true,
        description: "the root hash the tree must come to, a SHA-256 in hex",
    },
]);
const DESCRIPTION: &str = "reads a region of a partition through dm-verity, read-only, every block checked against a root as it's read, as extensions are; the device, given as the partition is, is in storage.Map.v1.result";

/// The partitions a region may be mapped of, by label: each one this
/// plugin gives a program whole and in the clear, and to whom, so a
/// mapping goes where its partition does.
pub type Given = Arc<Mutex<BTreeMap<String, (String, u32, u32)>>>;

/// Takes mappings forever, starting again on a fresh connection if one
/// breaks. `given` is each partition's device, user and group, as the
/// plugin gives them.
pub fn run(socket: &Path, given: &Given) -> ! {
    let mut mapped = BTreeMap::new();
    loop {
        if let Err(err) = take(socket, given, &mut mapped) {
            println!("volumes: taking mappings failed: {err}; again in a second");
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// A mapping's answer, and each field it may hold.
const MAPPED: Described = Described::new_answer(
    "storage.Map.v1.result",
    "a mapping a program asked for of a region of a volume to a device of its own",
    &[
        Observed {
            name: "phase",
            shape: Shape::Choice(&["running", "done", "failed"]),
            nature: Nature::Fact,
            description: "running while it maps, then done with the device, or failed",
        },
        Observed {
            name: "device",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the device the region is mapped to",
        },
        Observed {
            name: "root",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the dm-verity root hash the mapping was asked for, so the asker knows its answer",
        },
        Observed {
            name: "reason",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "why it failed",
        },
        Observed {
            name: "requester",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "who asked",
        },
    ],
);

fn take(
    socket: &Path,
    given: &Given,
    mapped: &mut BTreeMap<String, String>,
) -> Result<(), Box<dyn Error>> {
    let mut writer = Client::connect(socket)?;
    writer.claim_request(
        &Collection::new(NAMESPACE, MAP),
        LIFETIME,
        &config::schema::published(&SHAPE, DESCRIPTION),
        MAPPED.r#type(),
    )?;
    let states = MAPPED.r#type();
    writer.claim_unmarked_described(
        &[Collection::new(NAMESPACE, states)],
        &MAPPED.published(&[], &[]),
    )?;
    let mut watch = Client::connect(socket)?.watch(&Collection::new(NAMESPACE, MAP))?;
    loop {
        let Event::Created(intent) = watch.next_event()? else {
            continue;
        };
        let spec = String::from_utf8_lossy(&intent.spec).into_owned();
        let field = |name: &str| {
            spec.lines()
                .find_map(|line| line.strip_prefix(&format!("{name}: ")))
                .map(|value| value.trim().trim_matches('"').to_owned())
        };
        let requester = field("requester").unwrap_or_else(|| "someone".to_owned());
        let key = Key::new(NAMESPACE, states, &intent.key.id);
        let source = format!("{NAMESPACE}/{MAP}/{}", intent.key.id);
        let running = writer.create(
            key.clone(),
            MAPPED.write_answer("running", &[], &requester, &source),
        )?;
        // The root it was asked for, so the asker knows its answer.
        let root = field("root").unwrap_or_default().to_ascii_lowercase();
        let root = (config::field!(MAPPED, "root"), root);
        let result = match map(&field, given, mapped) {
            Ok(device) => MAPPED.write_answer(
                "done",
                &[(config::field!(MAPPED, "device"), device), root],
                &requester,
                &source,
            ),
            Err(why) => {
                println!("volumes: a mapping {requester} asked for failed: {why}");
                MAPPED.write_answer(
                    "failed",
                    &[(config::field!(MAPPED, "reason"), why), root],
                    &requester,
                    &source,
                )
            }
        };
        writer.update(&key, running.version, result)?;
    }
}

/// Maps the region the ask's fields say, or gives the device it's mapped
/// as already.
fn map(
    field: &dyn Fn(&str) -> Option<String>,
    given: &Given,
    mapped: &mut BTreeMap<String, String>,
) -> Result<String, String> {
    let number = |name: &str| -> Result<u64, String> {
        field(name)
            .ok_or_else(|| format!("a mapping names its {name}"))?
            .parse()
            .map_err(|_| format!("its {name} isn't a whole number"))
    };
    let label = field("partition").ok_or("a mapping names its partition")?;
    let region = Region {
        offset: number("offset")?,
        size: number("length")?,
        tree: number("tree")?,
        root: field("root")
            .ok_or("a mapping names its root")?
            .to_ascii_lowercase(),
    };
    region.valid()?;
    let (path, user, group) = crate::lock(given)
        .get(&label)
        .cloned()
        .ok_or_else(|| format!("{label} isn't a partition given to a program in the clear"))?;
    let size = std::fs::File::open(&path)
        .and_then(|mut file| std::io::Seek::seek(&mut file, std::io::SeekFrom::End(0)))
        .map_err(|err| format!("{path}: {err}"))?;
    let end = |start: u64, length: u64| start.checked_add(length);
    let data_end = end(region.offset, region.blocks() * volumes::extension::BLOCK);
    let tree_end = end(region.tree, volumes::extension::BLOCK * 2);
    if data_end.is_none_or(|e| e > size) || tree_end.is_none_or(|e| e > size) {
        return Err(format!("the region isn't inside {label}"));
    }
    let name = format!("{label}-{}-{}", region.offset, region.root);
    if let Some(device) = mapped.get(&name) {
        return Ok(device.clone());
    }
    let device = crate::verified(&name, &region, &path).map_err(|err| err.to_string())?;
    crate::give(&device, user, group, 0o440).map_err(|err| format!("{device}: {err}"))?;
    println!(
        "volumes: {label} at {} read through dm-verity as {device}, root {}",
        region.offset, region.root
    );
    mapped.insert(name, device.clone());
    Ok(device)
}
