// SPDX-License-Identifier: MPL-2.0

//! A driver set's devices: what the kernel modules an image carries make,
//! and who may use it, written as data the set ships beside its modules,
//! [`PATH`], so init names no driver and a new set is a new file.
//!
//! The file is one YAML document, as `/etc/board` is; a comment says why.
//! Each set's comes from the repository's `src/machine/kernel/<set>.devices`,
//! which its build script copies in.
//!
//! ```text
//! group: gpu
//! node:
//!   - path: /dev/nvidiactl
//!     major: nvidia
//!     minor: 255
//! grant:
//!   - /dev/nvmap
//!   - /dev/nvhost-*-gpu
//! ready: /dev/nvgpu/igpu0
//! ```
//!
//! - `group`: the group every node below is given to, 0660, owned by
//!   root. Once.
//! - `node`: each character device init makes, for a driver that registers
//!   its devices without making their nodes, so devtmpfs never shows them:
//!   its `path`, its `major`, as a number or as the name the driver
//!   registers in `/proc/devices` (for a major the kernel hands out at
//!   load), and its `minor`.
//! - `grant`: each node the driver makes itself, given to the group as it
//!   appears: a path, or a pattern whose last part holds one `*`, standing
//!   for any part of a name; `<dir>/*` is everything in that directory.
//! - `ready`: the node whose appearance says the driver has made its
//!   nodes, which init waits for (60 s at most) before giving them; at
//!   most once.
//!
//! - `fault`: what the driver's fault lines in the kernel's log look like,
//!   and what its codes are called, for the kernel plugin to make records
//!   of; [`fault`] says how it reads. A set without it has none.
//!
//! Every path is under `/dev`, with no `.` or `..` in it: init changes
//! the owners of what this file names, so it names devices alone.

pub mod fault;

/// Where an image keeps its driver set's devices.
pub const PATH: &str = "/lib/modules/devices";

/// A driver set's devices, as [`PATH`] says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Devices {
    /// The group given every node.
    pub group: String,
    /// The nodes to make.
    pub nodes: Vec<Node>,
    /// The nodes the driver makes, to give.
    pub grants: Vec<Grant>,
    /// The node to wait for.
    pub ready: Option<String>,
    /// What its faults look like in the kernel's log.
    pub faults: Vec<fault::Fault>,
}

/// A character device node to make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub path: String,
    pub major: Major,
    pub minor: u32,
}

/// A device's major number, fixed or registered at load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Major {
    Number(u32),
    /// The name a driver registers its major as, in `/proc/devices`.
    Named(String),
}

impl Major {
    /// The number, looking a named one up in `/proc/devices`' text;
    /// `None` while the driver hasn't registered it.
    pub fn resolve(&self, proc_devices: &str) -> Option<u32> {
        match self {
            Self::Number(number) => Some(*number),
            Self::Named(name) => major(proc_devices, name),
        }
    }
}

/// A node, or nodes, a driver makes itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    /// The directory the nodes are in.
    pub dir: String,
    /// Their name, or the parts before and after its `*`.
    name: Name,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Name {
    Exact(String),
    Pattern { before: String, after: String },
}

impl Grant {
    /// Whether a node named `name`, in [`Grant::dir`], is one.
    pub fn matches(&self, name: &str) -> bool {
        match &self.name {
            Name::Exact(exact) => name == exact,
            Name::Pattern { before, after } => name.starts_with(before) && name.ends_with(after),
        }
    }
}

/// Reads a driver set's devices from [`PATH`]'s text.
pub fn parse(text: &str) -> Result<Devices, String> {
    let mut group = None;
    let mut nodes = Vec::new();
    let mut grants = Vec::new();
    let mut ready = None;
    let (entries, faults) = entries(text)?;
    for (key, value) in entries {
        let (key, value) = (key.as_str(), value.as_str());
        let line = format!("{key}: {value}");
        match key {
            "group" if group.is_none() && !value.is_empty() && !value.contains(' ') => {
                group = Some(value.to_owned());
            }
            "group" => return Err(format!("{line}: one group, given once")),
            "node" => {
                nodes.push(node(value).ok_or_else(|| {
                    format!("{line}: a node is <path> char <major or name> <minor>")
                })?)
            }
            "grant" => grants.push(grant(value).ok_or_else(|| {
                format!("{line}: a grant is a path under /dev, its last part holding at most one *")
            })?),
            "ready" if ready.is_none() && device(value) => ready = Some(value.to_owned()),
            "ready" => return Err(format!("{line}: one path under /dev, given once")),
            _ => return Err(format!("{line}: there's no {key}")),
        }
    }
    let group = group.ok_or("no group")?;
    Ok(Devices {
        group,
        nodes,
        grants,
        ready,
        faults,
    })
}

/// The major the character driver `name` registered, from
/// `/proc/devices`' text.
pub fn major(proc_devices: &str, name: &str) -> Option<u32> {
    proc_devices
        .lines()
        .skip_while(|line| line.trim() != "Character devices:")
        .skip(1)
        .take_while(|line| !line.trim().is_empty())
        .find_map(|line| {
            let (number, registered) = line.trim().split_once(' ')?;
            (registered.trim() == name).then(|| number.parse().ok())?
        })
}

/// The file's keys and values, a list's items each its own: a node's as
/// `<path> char <major> <minor>`; and its faults, read apart.
type Read = (Vec<(String, String)>, Vec<fault::Fault>);

fn entries(text: &str) -> Result<Read, String> {
    use yaml::Value;
    let not = |why: String| format!("it is not YAML: {why}");
    let mut documents = yaml::parse(text).map_err(not)?;
    let fields = match documents.pop() {
        Some((_, Value::Map(fields))) if documents.is_empty() => fields,
        _ => return Err(not("the file is one map".to_owned())),
    };
    let mut entries = Vec::new();
    let mut faults = None;
    for (key, value) in fields {
        match (key.as_str(), value) {
            ("fault", _) if faults.is_some() => return Err("fault: given once".to_owned()),
            ("fault", value) => faults = Some(fault::parse(&value)?),
            (_, Value::Scalar(text)) => entries.push((key, text)),
            ("node", Value::List(nodes)) => {
                for node in nodes {
                    let Value::Map(fields) = &node else {
                        return Err("a node is its path, major and minor".to_owned());
                    };
                    if let Some((other, _)) = fields
                        .iter()
                        .find(|(name, _)| !["path", "major", "minor"].contains(&name.as_str()))
                    {
                        return Err(format!("{other} isn't a key a node has"));
                    }
                    let field = |name: &str| node.get(name).and_then(Value::as_str).unwrap_or("");
                    entries.push((
                        key.clone(),
                        format!(
                            "{} char {} {}",
                            field("path"),
                            field("major"),
                            field("minor")
                        ),
                    ));
                }
            }
            (_, Value::List(items)) => {
                for item in items {
                    let Value::Scalar(item) = item else {
                        return Err(format!("{key} lists something that isn't text"));
                    };
                    entries.push((key.clone(), item));
                }
            }
            (_, Value::Map(_)) => return Err(format!("{key} isn't text or a list")),
        }
    }
    Ok((entries, faults.unwrap_or_default()))
}

fn node(value: &str) -> Option<Node> {
    let [path, kind, major, minor] = value.split(' ').collect::<Vec<_>>()[..] else {
        return None;
    };
    if kind != "char" || !device(path) || major.is_empty() {
        return None;
    }
    let major = match major.parse() {
        Ok(number) => Major::Number(number),
        Err(_) if !major.starts_with(|c: char| c.is_ascii_digit()) => {
            Major::Named(major.to_owned())
        }
        Err(_) => return None,
    };
    Some(Node {
        path: path.to_owned(),
        major,
        minor: minor.parse().ok()?,
    })
}

fn grant(value: &str) -> Option<Grant> {
    let (dir, name) = value.rsplit_once('/')?;
    if !device(value) || name.is_empty() || dir.contains('*') {
        return None;
    }
    let name = match name.split_once('*') {
        None => Name::Exact(name.to_owned()),
        Some((_, after)) if after.contains('*') => return None,
        Some((before, after)) => Name::Pattern {
            before: before.to_owned(),
            after: after.to_owned(),
        },
    };
    Some(Grant {
        dir: dir.to_owned(),
        name,
    })
}

/// Whether `path` names something under `/dev`, and only by plain names.
fn device(path: &str) -> bool {
    path.strip_prefix("/dev/").is_some_and(|rest| {
        rest.split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
    })
}

#[cfg(test)]
mod tests {
    use super::{Major, Node, PATH, major, parse};

    /// The Jetson's, as `src/machine/kernel/nvgpu.devices` has it.
    const NVGPU: &str = "\
# Why each line is there.
group: gpu
grant:
  - /dev/nvmap
  - /dev/host1x-fence
  - \"/dev/nvgpu/igpu0/*\"
  - \"/dev/nvhost-*-gpu\"
  - \"/dev/dri/renderD*\"
  - \"/dev/dri/card*\"
ready: /dev/nvgpu/igpu0
";

    /// What DGX OS's `/proc/devices` gave on a Spark, in part.
    const PROC_DEVICES: &str = "\
Character devices:
  1 mem
195 nvidia
195 nvidia-modeset
195 nvidiactl
498 nvidia-uvm
501 nvidia-caps

Block devices:
259 blkext
498 not-a-char
";

    #[test]
    fn the_jetsons_set_reads_and_matches_what_it_did() {
        let devices = parse(NVGPU).unwrap();
        assert_eq!(devices.group, "gpu");
        assert!(devices.nodes.is_empty());
        assert_eq!(devices.ready.as_deref(), Some("/dev/nvgpu/igpu0"));
        let given = |dir: &str, name: &str| {
            devices
                .grants
                .iter()
                .any(|grant| grant.dir == dir && grant.matches(name))
        };
        assert!(given("/dev", "nvmap"));
        assert!(given("/dev", "host1x-fence"));
        assert!(given("/dev/nvgpu/igpu0", "ctrl"));
        assert!(given("/dev/nvgpu/igpu0", "anything"));
        // nvhost's nodes ending -gpu, nvhost-gpu itself among them, as
        // init's own list gave them.
        assert!(given("/dev", "nvhost-ctrl-gpu"));
        assert!(given("/dev", "nvhost-gpu"));
        assert!(!given("/dev", "nvhost-ctrl"));
        assert!(given("/dev/dri", "renderD128"));
        assert!(given("/dev/dri", "card0"));
        assert!(!given("/dev/dri", "by-path"));
        assert!(!given("/dev", "nvmap2"));
        assert!(!given("/dev", "tpm0"));
    }

    #[test]
    fn a_sets_own_nodes_find_their_majors() {
        let devices = parse(
            "group: gpu\nnode:\n  - path: /dev/nvidiactl\n    major: 195\n    minor: 255\n  - path: /dev/nvidia0\n    major: 195\n    minor: 0\n  - path: /dev/nvidia-uvm\n    major: nvidia-uvm\n    minor: 0\n  - path: /dev/nvidia-uvm-tools\n    major: nvidia-uvm\n    minor: 1\n",
        )
        .unwrap();
        assert_eq!(
            devices.nodes[2],
            Node {
                path: "/dev/nvidia-uvm".to_owned(),
                major: Major::Named("nvidia-uvm".to_owned()),
                minor: 0,
            }
        );
        let made: Vec<_> = devices
            .nodes
            .iter()
            .map(|node| {
                (
                    node.path.as_str(),
                    node.major.resolve(PROC_DEVICES),
                    node.minor,
                )
            })
            .collect();
        assert_eq!(
            made,
            [
                ("/dev/nvidiactl", Some(195), 255),
                ("/dev/nvidia0", Some(195), 0),
                ("/dev/nvidia-uvm", Some(498), 0),
                ("/dev/nvidia-uvm-tools", Some(498), 1),
            ]
        );
        assert_eq!(major(PROC_DEVICES, "nvidia"), Some(195));
        // Only character devices count, and a driver not loaded has none.
        assert_eq!(major(PROC_DEVICES, "not-a-char"), None);
        assert_eq!(major(PROC_DEVICES, "blkext"), None);
        assert_eq!(major(PROC_DEVICES, "nvidia-nvlink"), None);
        assert_eq!(major("", "nvidia"), None);
    }

    /// Every set the kernel's build ships reads.
    #[test]
    fn every_set_in_the_tree_reads() {
        let kernel = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../kernel");
        let mut read = 0;
        for entry in std::fs::read_dir(kernel).unwrap().flatten() {
            if entry.path().extension().is_some_and(|e| e == "devices") {
                let text = std::fs::read_to_string(entry.path()).unwrap();
                parse(&text).unwrap_or_else(|why| panic!("{}: {why}", entry.path().display()));
                read += 1;
            }
        }
        assert!(read >= 2, "{read}");
    }

    /// The nvidia set's fault line, as the tree ships it, against a DGX
    /// Spark's line as a public forum post quotes it.
    #[test]
    fn the_nvidia_sets_fault_line_reads_the_sparks() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../kernel/nvidia.devices");
        let devices = parse(&std::fs::read_to_string(path).unwrap()).unwrap();
        let [fault] = &devices.faults[..] else {
            panic!("{:?}", devices.faults);
        };
        assert_eq!(fault.driver, "nvidia");
        let matched = fault
            .line
            .matches("NVRM: Xid (PCI:000f:01:00): 119, Timeout after 7s of waiting for RPC response from GPU0 GSP!")
            .unwrap();
        assert_eq!(matched.device.as_deref(), Some("PCI:000f:01:00"));
        assert_eq!(matched.code, "119");
        assert_eq!(
            matched.text,
            "Timeout after 7s of waiting for RPC response from GPU0 GSP!"
        );
        assert_eq!(
            fault.code("119").map(|code| code.name.as_str()),
            Some("GSP_RPC_TIMEOUT")
        );
        // A code the table doesn't list is a fault still, with no name.
        assert_eq!(fault.code("999"), None);
        // The Jetson's set has none yet.
        assert!(parse(NVGPU).unwrap().faults.is_empty());
    }

    #[test]
    fn a_file_that_isnt_whole_or_reaches_outside_dev_is_refused() {
        for text in [
            "",
            "grant:\n  - /dev/nvmap\n",
            "group: gpu\ngroup: gpu\n",
            "group: \"\"\n",
            "group: gpu video\n",
            "group: gpu\nready: /dev/a\nready: /dev/b\n",
            "group: gpu\nready: /run/node\n",
            "group: gpu\ngrant:\n  - /etc/passwd\n",
            "group: gpu\ngrant:\n  - /dev/../etc/passwd\n",
            "group: gpu\ngrant:\n  - /dev/./nvmap\n",
            "group: gpu\ngrant:\n  - /dev//nvmap\n",
            "group: gpu\ngrant:\n  - /dev/\n",
            "group: gpu\ngrant:\n  - \"/dev/*/x\"\n",
            "group: gpu\ngrant:\n  - \"/dev/a*b*\"\n",
            "group: gpu\nnode:\n  - path: /dev/x\n    major: 8\n    minor: 0\n    kind: block\n",
            "group: gpu\nnode:\n  - path: /dev/x\n    major: 195\n",
            "group: gpu\nnode:\n  - path: /dev/x\n    major: 1nvidia\n    minor: 0\n",
            "group: gpu\nnode:\n  - path: /dev/x\n    major: nvidia\n    minor: minor\n",
            "group: gpu\nnode:\n  - path: /tmp/x\n    major: 195\n    minor: 0\n",
            "group: gpu\nmodule: nvidia\n",
            "group: gpu\nnot a line\n",
            "group=gpu\ngrant=/dev/nvmap\n",
        ] {
            assert!(parse(text).is_err(), "{text:?} was taken");
        }
        assert_eq!(PATH, "/lib/modules/devices");
    }
}
