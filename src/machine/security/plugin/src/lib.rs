// SPDX-License-Identifier: MPL-2.0

//! A program's declaration describes its role, identity and grants. The
//! measured boot image supplies every declaration at `/etc/plugins/<name>.yaml`.
//! Start at [Inventory::load] to follow how the node checks the whole set
//! before it trusts any one file.
//!
//! ```yaml
//! description: Manages the node's links
//! path: /bin/plugins/network
//! user: 1006
//! capability:
//!   - NET_ADMIN
//! type:
//!   - network.Link.v1.state
//! ```

pub mod inventory;
pub use inventory::Inventory;
pub mod jobs;
pub mod kernel;
pub mod reading;
pub mod satisfied;
pub mod status;
#[cfg(test)]
mod tests;

/// One plugin's declaration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Declaration {
    /// Its name, the file's: what its user, status file and log go by.
    pub name: String,
    /// What it is, in a line (rule 1: each part describes itself), from its
    /// `description=` line: one without is refused, at build by xtask and at
    /// boot by init.
    pub description: String,
    /// Its program, in the image's `/bin` or inside its extension.
    pub path: String,
    /// What it's started with.
    pub args: Vec<String>,
    /// Its user, which is its group too.
    pub user: u32,
    /// Other groups, by name: a device's (`tpm`, `disk`, `gpu`) or a
    /// program's (`api`).
    pub groups: Vec<String>,
    /// Its capabilities, by name without `CAP_`, such as `NET_ADMIN`.
    pub capabilities: Vec<String>,
    /// The types it writes, each `<namespace>/<type>`, from its `type=`
    /// lines (a type alone is in the namespace its name starts with): it
    /// alone claims each, and reads what it writes. A type has one writer.
    pub types: Vec<(String, String)>,
    /// Responses served directly through this program's socket. A service
    /// output grants neither a record writer nor a namespace claim.
    pub serves: Vec<String>,
    /// Each exact configuration grant reserves its verdict in `types`.
    pub judges: Vec<String>,
    /// Exact types this writer contributes to the installation checks.
    pub prerequisites: Vec<String>,
    /// Exact collections where this program may reserve cleanup.
    /// The program name labels its own obligation.
    pub cleanup: Vec<String>,
    /// The namespaces it writes in, from its types: where it may set
    /// conditions.
    pub namespaces: Vec<String>,
    /// Its eBPF probes' object, a file in the signed image (`probes=`),
    /// which the loader loads for it: no plugin holds `CAP_BPF`.
    pub probes: Option<String>,
    /// Where each of its probes may attach, `probe=<program>:<category>/<name>`
    /// a tracepoint each: the loader attaches only these.
    pub probe: Vec<(String, String, String)>,
    /// What it may ask of the store beyond reading and claiming in its
    /// namespaces: `apply`, `apply:<scope>`, `power`, and the rest of
    /// letters and a reach (`pki::valid`), one `permission=` line each. Without any, it may
    /// apply nothing at all, config or intent.
    pub permissions: Vec<String>,
    /// What it may write under `/run`: writable in its mount namespace,
    /// and allowed by Landlock.
    pub writable: Vec<String>,
    /// Writable in its mount namespace but not allowed by Landlock: only
    /// for a test that Landlock stands behind the namespace.
    pub unguarded: Vec<String>,
    /// What Landlock alone lets it write, outside `/run` and with no mount
    /// of its own: such as `/proc/self/task`, its own threads' names,
    /// resolved as the sandbox is made, to the program's own process.
    pub sandbox: Vec<String>,
    /// The ports it may bind, from its `bind=tcp/<port>` and
    /// `bind=udp/<port>` lines. With any, Landlock fences its network: it
    /// binds only these and connects to none. With none, its network is
    /// as every program's.
    pub bind: Vec<Port>,
    /// The most memory its cgroup may use, in bytes (`memory=256MiB`):
    /// its `memory.max`.
    pub memory: Option<u64>,
    /// The CPU time its cgroup may use, in microseconds of each
    /// [`CPU_PERIOD`] (`cpu=0.5` is half a CPU): its `cpu.max`.
    pub cpu: Option<u64>,
    /// Whether, and how, it mounts: which Landlock forbids.
    pub mounts: Mounts,
    /// Whether it starts before the disk keys are locked.
    pub early: bool,
    /// The extension it comes in, which must be mounted, with `path`
    /// inside it.
    pub extension: Option<String>,
    /// Whether it may apply intents for its callers, with their
    /// permissions (`Client::apply_for`), as inference's agents do for
    /// whoever asked them: `delegate=yes`.
    pub delegate: bool,
    /// What it asks of the kernel, one `kernel=` line each: a config line
    /// or `cmdline <options>` (`kernel::Requirement`), which the build
    /// holds the kernel to.
    pub kernel: Vec<kernel::Requirement>,
    /// What it waits on before it goes on, each a condition,
    /// `<namespace>/<name>`, one item of its `wait` list each, such as
    /// `storage/opened`: what the check of an image's wants
    /// (`satisfied`) holds to a producer and to no loop of waits.
    pub waits: Vec<String>,
    /// What it needs the board to say, each a key of the board's file and
    /// a value it gives, its [`BOARD`] map's entries, such as `tee: ree`:
    /// the build ships it only on a board whose file carries every one,
    /// and refuses an image that carries it on one that doesn't. Read at
    /// build time alone; init doesn't use it.
    pub boards: Vec<(String, String)>,
    /// How much of the recent past of measurements the store keeps, its
    /// [`SERIES`] map: `window`, how far back, in seconds, and `points`,
    /// the most points in all. The store program's alone.
    pub series: Option<(u64, usize)>,
    /// The programs it connects to over a unix socket, by name, its
    /// `reach` list: init holds it to them with Landlock (each one's
    /// socket folder, `/run/node/run/<name>`), but for a program that
    /// mounts (boot, volumes), which runs without Landlock and carries its
    /// reach for the map alone; a name no program in the tree has is a gap
    /// (`satisfied::unreached`). None: it connects to nobody.
    pub reach: Vec<String>,
    /// What its probes read, each a declared entry (`reading`): probes as
    /// data.
    pub readings: Vec<reading::Reading>,
    /// The size of its probes' ring of rare events, in bytes (`ring`).
    pub ring: Option<u64>,
    /// How often its readings are read, in milliseconds (`every`).
    pub every: Option<u64>,
    /// How far its facts look back, in milliseconds (`window`).
    pub window: Option<u64>,
}

/// One key a declaration, a `series` map, a probe reading entry, or a
/// reading's `limit` may hold: its name and what it means. Built `const`: a
/// row without a name or description fails the build (rule 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub name: &'static str,
    pub description: &'static str,
}

impl Key {
    pub const fn new(name: &'static str, description: &'static str) -> Self {
        if is_blank(name) || is_blank(description) {
            panic!("each declaration key says its name and what it is");
        }
        Self { name, description }
    }
}

/// Whether `text` is empty or ASCII whitespace only, in a `const`.
const fn is_blank(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if !bytes[at].is_ascii_whitespace() {
            return false;
        }
        at += 1;
    }
    true
}

/// Whether `a` and `b` are equal strings, in a `const`.
const fn same_str(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut at = 0;
    while at < a.len() {
        if a[at] != b[at] {
            return false;
        }
        at += 1;
    }
    true
}

/// Fails the build if any key name appears twice in `keys`.
pub(crate) const fn assert_unique(keys: &[Key]) {
    let mut i = 0;
    while i < keys.len() {
        let mut j = i + 1;
        while j < keys.len() {
            if same_str(keys[i].name, keys[j].name) {
                panic!("each declaration key appears once in its table");
            }
            j += 1;
        }
        i += 1;
    }
}

/// Whether `keys` holds a row named `name`.
pub(crate) fn has_key(keys: &[Key], name: &str) -> bool {
    keys.iter().any(|key| key.name == name)
}

/// Every top-level key a plugin declaration may hold, each with what it
/// means. The parser looks each key up here first, so no key can be
/// accepted without a row.
pub const KEYS: &[Key] = &[
    Key::new("description", "what the program is, in a line (required)"),
    Key::new(
        "path",
        "absolute path to the program's executable in the signed image or its extension (required)",
    ),
    Key::new(
        "args",
        "list of command-line arguments passed to the program",
    ),
    Key::new(
        "user",
        "numeric user ID (and primary group ID; never 0) the program runs as (required)",
    ),
    Key::new(
        "group",
        "list of supplementary groups by name: a device group (tpm, disk, gpu) or another program's group",
    ),
    Key::new(
        "capability",
        "list of Linux ambient capabilities without CAP_, never any of REFUSED",
    ),
    Key::new(
        "cleanup",
        "exact record types where this program may delay removal until it finishes its own work",
    ),
    Key::new(
        "prerequisite",
        "state types this program writes as installation prerequisites",
    ),
    Key::new(
        "judge",
        "exact namespaces whose configuration this program judges, including their verdict outputs",
    ),
    Key::new(
        "type",
        "list of store types the program writes (<type> or <namespace>/<type>)",
    ),
    Key::new(
        "serves",
        "exact response types served on this program's socket without writing records",
    ),
    Key::new(
        "probes",
        "absolute path to the program's eBPF probes object in the signed image",
    ),
    Key::new(
        "probe",
        "list of tracepoints its probes may attach to (<program>:<category>/<name>)",
    ),
    Key::new(
        "permission",
        "list of store permissions the program holds beyond writing its own types",
    ),
    Key::new(
        "writable",
        "list of paths under /run writable in its mount namespace and Landlock ruleset",
    ),
    Key::new(
        "unguarded",
        "list of paths writable in its mount namespace but not Landlock, for sandbox testing",
    ),
    Key::new(
        "sandbox",
        "list of paths outside /run writable in Landlock alone, with no mount",
    ),
    Key::new(
        "bind",
        "list of ports (tcp/<port> or udp/<port>) the program may bind under Landlock network fencing",
    ),
    Key::new(
        "memory",
        "maximum memory its cgroup may use (KiB, MiB, or GiB), set as memory.max",
    ),
    Key::new(
        "cpu",
        "CPU quota in CPUs (up to two decimal places, at least 0.01), set as cpu.max",
    ),
    Key::new(
        "mounts",
        "whether and how the program mounts (own or shared; runs without Landlock)",
    ),
    Key::new(
        "start",
        "startup phase: early starts the program before the disk keys are locked",
    ),
    Key::new(
        "extension",
        "name of the extension carrying the program, whose path lives under /extensions/<extension>/",
    ),
    Key::new(
        "delegate",
        "delegate: yes allows the program to apply intents on behalf of a caller",
    ),
    Key::new(
        "kernel",
        "list of kernel requirements (a CONFIG_... line or cmdline <options>[ or <config>])",
    ),
    Key::new(
        "wait",
        "list of conditions (<namespace>/<name>) the program waits on before continuing",
    ),
    Key::new(
        BOARD,
        "map of board file key-value pairs required for this program to ship on a board",
    ),
    Key::new(
        "reach",
        "list of program names whose Unix socket folders this program may connect to under Landlock",
    ),
    Key::new(
        SERIES,
        "map (window and points) bounding the store's in-memory measurement series",
    ),
    Key::new(
        READING,
        "list of eBPF probe reading entries declaring what kernel events feed which state records",
    ),
    Key::new(
        "ring",
        "size of the program's probes event ring buffer (KiB, MiB, or GiB)",
    ),
    Key::new(
        "every",
        "how often the program reads its probe readings (a duration such as 1s or 1m)",
    ),
    Key::new(
        "window",
        "how far back the program's probe facts look (a duration such as 1s or 1m)",
    ),
];

/// Every key a declaration's `series` map may hold, each with what it means.
pub const SERIES_KEYS: &[Key] = &[
    Key::new(
        "window",
        "how far back measurement series reach, as whole hours, minutes, or seconds (such as 1h, 30m, 90s)",
    ),
    Key::new(
        "points",
        "maximum number of measurement points kept in memory across all series",
    ),
];

const _: () = {
    assert_unique(KEYS);
    assert_unique(SERIES_KEYS);
};

/// The key a declaration lists its probes' entries under.
pub const READING: &str = "reading";

/// The key a declaration names what it needs of the board with.
pub const BOARD: &str = "board";

/// The key the store program's declaration bounds the series of
/// measurements with, a map of `window` (`1h`, `30m`, `90s`) and `points`.
pub const SERIES: &str = "series";

/// What a plugin mounts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mounts {
    /// Nothing: its own mount namespace, and Landlock.
    #[default]
    No,
    /// What only it sees, in its own mount namespace, such as the EFI
    /// partition: no Landlock.
    Own,
    /// What every program uses, such as the volumes and extensions: init's
    /// mount namespace, and no Landlock.
    Shared,
}

/// A port a plugin may bind, with its protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Port {
    Tcp(u16),
    Udp(u16),
}

impl std::fmt::Display for Port {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Tcp(port) => write!(f, "tcp/{port}"),
            Self::Udp(port) => write!(f, "udp/{port}"),
        }
    }
}

/// The period a cgroup's CPU time is counted over, in microseconds, as
/// `cpu.max` has it by default: a `cpu` of 1 is all of it.
pub const CPU_PERIOD: u64 = 100_000;

/// The units a `memory=` line may give its size in, by the bytes in each.
const UNITS: [(&str, u64); 3] = [("GiB", 1 << 30), ("MiB", 1 << 20), ("KiB", 1 << 10)];

/// Capabilities no declaration may have, whatever an org accepted: each
/// could undo what attestation proves.
pub const REFUSED: [&str; 7] = [
    "SYS_MODULE",
    "SYS_RAWIO",
    "SYS_BOOT",
    "SYS_PTRACE",
    "SETPCAP",
    "MAC_ADMIN",
    "MAC_OVERRIDE",
];

/// The keys whose value is a list, one item each, as a declaration writes
/// them; every other key is one text, and `board` a map.
const LISTS: [&str; 17] = [
    "args",
    "group",
    "capability",
    "judge",
    "cleanup",
    "prerequisite",
    "type",
    "serves",
    "probe",
    "permission",
    "writable",
    "unguarded",
    "sandbox",
    "bind",
    "kernel",
    "wait",
    "reach",
];

/// A declaration's YAML as its entries, each a key and one value: a list's
/// items each, and the board's lines each as `<key>=<value>`. Refused,
/// naming the key, where a list stands for one text or one text for a list.
fn entries(text: &str) -> Result<Vec<(String, String)>, String> {
    use yaml::Value;
    let documents = yaml::parse(text).map_err(|why| format!("it is not YAML: {why}"))?;
    let fields = match documents.as_slice() {
        [(_, Value::Map(fields))] => fields,
        [] => return Ok(Vec::new()),
        _ => return Err("a declaration is one YAML document of keys".to_owned()),
    };
    let mut out = Vec::new();
    for (key, value) in fields {
        if key == "namespace" {
            return Err(match value.as_str() {
                Some(value) => format!(
                    "namespace={value}: a declaration names each type it writes, type=<type>"
                ),
                None => {
                    "namespace: a declaration names each type it writes, type=<type>".to_owned()
                }
            });
        }
        if !has_key(KEYS, key) {
            return Err(format!("{key} is no key of a declaration"));
        }
        // Its probes' entries, maps each: read on their own.
        if key == READING {
            continue;
        }
        let mapped = key.as_str() == BOARD || key.as_str() == SERIES;
        match (value, LISTS.contains(&key.as_str()), mapped) {
            (Value::Map(lines), _, true) => {
                for (name, line) in lines {
                    let line = line
                        .as_str()
                        .ok_or_else(|| format!("{key}: {name} is not one text"))?;
                    out.push((key.clone(), format!("{name}={line}")));
                }
            }
            (Value::List(items), true, false) => {
                for item in items {
                    let item = item
                        .as_str()
                        .ok_or_else(|| format!("{key}: an item is not one text"))?;
                    out.push((key.clone(), item.to_owned()));
                }
            }
            (Value::Scalar(text), false, false) => out.push((key.clone(), text.clone())),
            (_, true, _) => return Err(format!("{key} is a list, one `- ` item a line")),
            (_, _, true) => return Err(format!("{key} is a map, a key a line")),
            (_, false, false) => return Err(format!("{key} is one text")),
        }
    }
    Ok(out)
}

impl Declaration {
    /// `text` as `name`'s declaration, or what's wrong with it.
    pub fn parse(name: &str, text: &str) -> Result<Self, String> {
        let mut declaration = Self {
            name: name.to_owned(),
            ..Self::default()
        };
        let mut user = None;
        for (key, value) in &entries(text)? {
            let (key, value) = (key.as_str(), value.as_str());
            if !has_key(KEYS, key) {
                return Err(format!("{key} is no key of a declaration"));
            }
            let path = || -> Result<String, String> {
                if value.starts_with('/')
                    && !value.contains("/../")
                    && !value.contains(char::is_whitespace)
                {
                    Ok(value.to_owned())
                } else {
                    Err(format!("{key}={value} is not an absolute path"))
                }
            };
            match key {
                "description" => declaration.description = value.to_owned(),
                "path" => declaration.path = path()?,
                "args" => declaration.args.push(value.to_owned()),
                "user" => {
                    user = Some(
                        value
                            .parse()
                            .map_err(|_| format!("user={value} is not a number"))?,
                    )
                }
                "group" => declaration.groups.push(value.to_owned()),
                "capability" => {
                    if REFUSED.contains(&value) {
                        return Err(format!("no plugin may have {value}"));
                    }
                    declaration.capabilities.push(value.to_owned());
                }
                "serves" => {
                    if !protocol::names::is_type(value)
                        || declaration.serves.iter().any(|ty| ty == value)
                    {
                        return Err(format!(
                            "serves={value} must name an exact versioned type once"
                        ));
                    }
                    declaration.serves.push(value.to_owned());
                }
                "cleanup" => {
                    if !protocol::names::is_type(value)
                        || declaration.cleanup.iter().any(|ty| ty == value)
                    {
                        return Err(format!(
                            "cleanup={value} must name an exact versioned type once"
                        ));
                    }
                    declaration.cleanup.push(value.to_owned());
                }
                "type" | "judge" | "prerequisite" => {
                    if key == "prerequisite" {
                        if !protocol::names::is_type(value) {
                            return Err(format!(
                                "prerequisite={value} must name an exact versioned type"
                            ));
                        }
                        declaration.prerequisites.push(value.to_owned());
                    }
                    let output;
                    let value = if key == "judge" {
                        if !protocol::names::is_namespace(value) {
                            return Err(format!("judge={value} must name an exact namespace"));
                        }
                        declaration.judges.push(value.to_owned());
                        output = protocol::configuration::CURRENT
                            .address(value, protocol::configuration::Role::Verdict);
                        &output
                    } else {
                        value
                    };
                    let (namespace, r#type) = match value.split_once('/') {
                        Some((namespace, r#type)) => (namespace, r#type),
                        None => (protocol::names::namespace(value), value),
                    };
                    if namespace.is_empty() || r#type.is_empty() || r#type.contains('/') {
                        return Err(format!(
                            "type={value} is neither a type nor <namespace>/<type>"
                        ));
                    }
                    let typed = (namespace.to_owned(), r#type.to_owned());
                    if declaration.types.contains(&typed) {
                        return Err(format!("type={value} is named twice"));
                    }
                    declaration.types.push(typed);
                    if !declaration.namespaces.iter().any(|n| n == namespace) {
                        declaration.namespaces.push(namespace.to_owned());
                    }
                }
                "probes" => declaration.probes = Some(path()?),
                "probe" => {
                    let shape = || format!("probe={value} isn't <program>:<category>/<name>");
                    let (program, at) = value.split_once(':').ok_or_else(shape)?;
                    let (category, name) = at.split_once('/').ok_or_else(shape)?;
                    if program.is_empty() || category.is_empty() || name.is_empty() {
                        return Err(shape());
                    }
                    declaration.probe.push((
                        program.to_owned(),
                        category.to_owned(),
                        name.to_owned(),
                    ));
                }
                "permission" => {
                    pki::valid(value)?;
                    declaration.permissions.push(value.to_owned());
                }
                "writable" => declaration.writable.push(path()?),
                "unguarded" => declaration.unguarded.push(path()?),
                "sandbox" => declaration.sandbox.push(path()?),
                "bind" => {
                    let port = value
                        .split_once('/')
                        .and_then(|(protocol, port)| {
                            let port = port.parse().ok()?;
                            match protocol {
                                "tcp" => Some(Port::Tcp(port)),
                                "udp" => Some(Port::Udp(port)),
                                _ => None,
                            }
                        })
                        .ok_or_else(|| format!("bind={value} isn't tcp/<port> or udp/<port>"))?;
                    if declaration.bind.contains(&port) {
                        return Err(format!("bind={value} is named twice"));
                    }
                    declaration.bind.push(port);
                }
                "memory" => declaration.memory = Some(memory(key, value)?),
                "ring" => declaration.ring = Some(memory(key, value)?),
                "every" | "window" => {
                    let ms = reading::duration(value)
                        .filter(|&ms| ms > 0)
                        .ok_or_else(|| {
                            format!("{key}={value} isn't a duration, such as 1s or 1m")
                        })?;
                    match key {
                        "every" => declaration.every = Some(ms),
                        _ => declaration.window = Some(ms),
                    }
                }
                "cpu" => declaration.cpu = Some(cpu(value)?),
                "mounts" => {
                    declaration.mounts = match value {
                        "own" => Mounts::Own,
                        "shared" => Mounts::Shared,
                        _ => return Err(format!("mounts={value} is neither own nor shared")),
                    }
                }
                "start" => match value {
                    "early" => declaration.early = true,
                    _ => return Err(format!("start={value} isn't early")),
                },
                "extension" => declaration.extension = Some(value.to_owned()),
                "delegate" => match value {
                    "yes" => declaration.delegate = true,
                    _ => return Err(format!("delegate={value} isn't yes")),
                },
                "kernel" => {
                    let requirement = kernel::Requirement::parse(value)
                        .map_err(|why| format!("kernel={value}: {why}"))?;
                    if declaration.kernel.contains(&requirement) {
                        return Err(format!("kernel={value} is named twice"));
                    }
                    declaration.kernel.push(requirement);
                }
                "wait" => {
                    let named = value.split_once('/').is_some_and(|(namespace, name)| {
                        !namespace.is_empty() && !name.is_empty() && !name.contains('/')
                    });
                    if !named || declaration.waits.iter().any(|wait| wait == value) {
                        return Err(format!(
                            "wait={value} is not <namespace>/<condition>, or is named twice"
                        ));
                    }
                    declaration.waits.push(value.to_owned());
                }
                BOARD => {
                    let need = value
                        .split_once('=')
                        .filter(|(key, value)| !key.is_empty() && !value.is_empty())
                        .map(|(key, value)| (key.to_owned(), value.to_owned()));
                    match need {
                        Some(need) if !declaration.boards.contains(&need) => {
                            declaration.boards.push(need);
                        }
                        _ => {
                            return Err(format!(
                                "{BOARD}={value} is not <key>=<value> of a board's file, or is named twice"
                            ));
                        }
                    }
                }
                "reach" => {
                    let named = !value.is_empty()
                        && value
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
                    if !named || declaration.reach.iter().any(|r| r == value) {
                        return Err(format!(
                            "reach={value} is not a program's name, or is named twice"
                        ));
                    }
                    declaration.reach.push(value.to_owned());
                }
                SERIES => {
                    let (window, points) = declaration.series.get_or_insert((0, 0));
                    let Some((name, text)) = value
                        .split_once('=')
                        .filter(|(name, _)| has_key(SERIES_KEYS, name))
                    else {
                        return Err(format!("{SERIES}: {value} is neither window nor points"));
                    };
                    match name {
                        "window" => {
                            *window = seconds(text).ok_or_else(|| {
                                format!("{SERIES}: window={text} isn't like 1h, 30m or 90s")
                            })?;
                        }
                        "points" => {
                            *points = text
                                .parse()
                                .map_err(|_| format!("{SERIES}: points={text} isn't a number"))?;
                        }
                        _ => return Err(format!("{SERIES}: {value} is neither window nor points")),
                    }
                }
                _ => return Err(format!("{key} is no key of a declaration")),
            }
        }
        if declaration.path.is_empty() {
            return Err("it names no path".to_owned());
        }
        if let Some((window, points)) = declaration.series
            && (window == 0 || points == 0)
        {
            return Err(format!(
                "{SERIES} gives both a window and points, neither none"
            ));
        }
        if declaration.description.trim().is_empty() {
            return Err("it doesn't say what it is: give it a description= line".to_owned());
        }
        declaration.user = user.ok_or("it names no user")?;
        if declaration.user == 0 {
            return Err("no plugin runs as root".to_owned());
        }
        if !declaration.bind.is_empty() && declaration.mounts != Mounts::No {
            return Err("bind= needs Landlock, which a plugin that mounts runs without".to_owned());
        }
        if let Some(extension) = &declaration.extension
            && !declaration
                .path
                .starts_with(&format!("/extensions/{extension}/"))
        {
            return Err(format!(
                "{} is outside its extension, {extension}",
                declaration.path
            ));
        }
        // Its probes' entries, each whole, each feeding a type it writes.
        if let Ok(documents) = yaml::parse(text)
            && let Some((_, document)) = documents.first()
            && let Some(listed) = document.get(READING)
        {
            declaration.readings = reading::readings(listed)?;
            let writes = |ty: &str| {
                declaration
                    .types
                    .iter()
                    .any(|(ns, t)| t == ty && ns == protocol::names::namespace(ty))
            };
            for entry in &declaration.readings {
                let kept = entry.keep.as_ref().map(|(_, record)| record.as_str());
                for record in std::iter::once(entry.record.as_str()).chain(kept) {
                    if !writes(record) {
                        return Err(format!(
                            "{READING}: {record} isn't a type its declaration writes"
                        ));
                    }
                }
            }
        }
        Ok(declaration)
    }

    /// A raw writer entry in an older file is readable but cannot
    /// substitute for a grant when building or stamping an image.
    pub fn check_roles(&self) -> Result<(), String> {
        use protocol::configuration::{CURRENT, Role};
        for ty in &self.serves {
            if self.types.iter().any(|(_, written)| written == ty) {
                return Err(format!("{}: {ty} is already a written record", self.name));
            }
        }
        for ty in &self.cleanup {
            if !protocol::names::is_type(ty)
                || CURRENT.role(protocol::names::namespace(ty), ty).is_some()
                || !pki::may(&self.permissions, 'r', ty, pki::Class::State)
            {
                return Err(format!(
                    "{}: cleanup of {ty} requires a readable observation",
                    self.name
                ));
            }
        }
        for ty in &self.prerequisites {
            let ns = protocol::names::namespace(ty);
            if !protocol::names::is_type(ty)
                || !self
                    .types
                    .iter()
                    .any(|(owner, name)| owner == ns && name == ty)
                || CURRENT.role(ns, ty).is_some()
            {
                return Err(format!(
                    "{}: prerequisite {ty} must be a type this program writes with no other protocol role",
                    self.name
                ));
            }
        }
        for (ns, ty) in &self.types {
            match CURRENT.role(ns, ty) {
                Some(Role::Verdict) if self.judges.contains(ns) => (),
                Some(Role::Verdict) => {
                    return Err(format!(
                        "{}: declare judge for {ns} instead of listing {ty} under type",
                        self.name
                    ));
                }
                Some(role) => return Err(format!("{}: {ty} is reserved for {role:?}", self.name)),
                None => (),
            }
        }
        Ok(())
    }

    /// As its file's text: YAML, a key a value, a list for each that may
    /// repeat, and the board's lines as a map.
    pub fn encode(&self) -> String {
        use yaml::Value;
        let text = |value: &str| Value::Scalar(value.to_owned());
        let list = |values: &[String]| Value::List(values.iter().map(|v| text(v)).collect());
        let mut entries: Vec<(String, Value)> = vec![
            ("description".to_owned(), text(&self.description)),
            ("path".to_owned(), text(&self.path)),
            ("args".to_owned(), list(&self.args)),
            ("user".to_owned(), text(&self.user.to_string())),
            ("group".to_owned(), list(&self.groups)),
            ("capability".to_owned(), list(&self.capabilities)),
        ];
        entries.push(("judge".to_owned(), list(&self.judges)));
        entries.push(("cleanup".to_owned(), list(&self.cleanup)));
        entries.push(("prerequisite".to_owned(), list(&self.prerequisites)));
        let types: Vec<String> = self
            .types
            .iter()
            .filter(|(_, ty)| !self.prerequisites.contains(ty))
            .filter(|(ns, ty)| {
                !(self.judges.contains(ns)
                    && protocol::configuration::CURRENT.role(ns, ty)
                        == Some(protocol::configuration::Role::Verdict))
            })
            .map(|(namespace, r#type)| {
                if protocol::names::namespace(r#type) == namespace {
                    r#type.clone()
                } else {
                    format!("{namespace}/{type}")
                }
            })
            .collect();
        entries.push(("type".to_owned(), list(&types)));
        entries.push(("serves".to_owned(), list(&self.serves)));
        if let Some(probes) = &self.probes {
            entries.push(("probes".to_owned(), text(probes)));
        }
        let probe: Vec<String> = self
            .probe
            .iter()
            .map(|(program, category, name)| format!("{program}:{category}/{name}"))
            .collect();
        entries.push(("probe".to_owned(), list(&probe)));
        entries.push(("permission".to_owned(), list(&self.permissions)));
        entries.push(("writable".to_owned(), list(&self.writable)));
        entries.push(("unguarded".to_owned(), list(&self.unguarded)));
        entries.push(("sandbox".to_owned(), list(&self.sandbox)));
        let bind: Vec<String> = self.bind.iter().map(Port::to_string).collect();
        entries.push(("bind".to_owned(), list(&bind)));
        if let Some(bytes) = self.memory {
            entries.push(("memory".to_owned(), text(&size(bytes))));
        }
        if let Some(quota) = self.cpu {
            entries.push(("cpu".to_owned(), text(&cpus(quota))));
        }
        if let Some(bytes) = self.ring {
            entries.push(("ring".to_owned(), text(&size(bytes))));
        }
        for (key, ms) in [("every", self.every), ("window", self.window)] {
            if let Some(ms) = ms {
                entries.push((key.to_owned(), text(&reading::spoken(ms))));
            }
        }
        match self.mounts {
            Mounts::No => {}
            Mounts::Own => entries.push(("mounts".to_owned(), text("own"))),
            Mounts::Shared => entries.push(("mounts".to_owned(), text("shared"))),
        }
        if self.early {
            entries.push(("start".to_owned(), text("early")));
        }
        if let Some(extension) = &self.extension {
            entries.push(("extension".to_owned(), text(extension)));
        }
        if self.delegate {
            entries.push(("delegate".to_owned(), text("yes")));
        }
        let kernel: Vec<String> = self.kernel.iter().map(kernel::Requirement::line).collect();
        entries.push(("kernel".to_owned(), list(&kernel)));
        entries.push(("wait".to_owned(), list(&self.waits)));
        entries.push(("reach".to_owned(), list(&self.reach)));
        entries.push((
            READING.to_owned(),
            Value::List(self.readings.iter().map(reading::Reading::value).collect()),
        ));
        if let Some((window, points)) = self.series {
            entries.push((
                SERIES.to_owned(),
                Value::Map(vec![
                    ("window".to_owned(), text(&duration(window))),
                    ("points".to_owned(), text(&points.to_string())),
                ]),
            ));
        }
        entries.push((
            BOARD.to_owned(),
            Value::Map(
                self.boards
                    .iter()
                    .map(|(key, value)| (key.clone(), text(value)))
                    .collect(),
            ),
        ));
        // Unset is left out: an empty list, or a board that asks nothing.
        entries.retain(|(_, value)| match value {
            Value::List(items) => !items.is_empty(),
            Value::Map(entries) => !entries.is_empty(),
            Value::Scalar(text) => !text.is_empty(),
        });
        yaml::render(&Value::Map(entries))
    }

    /// Each board line it needs that `board`, a board's file, doesn't
    /// carry, said in words: none when it may ship there. A key a board
    /// gives more than once, such as `extension`, matches any of its
    /// values.
    pub fn unmet_on(&self, board: &str) -> Vec<String> {
        // The board's file, YAML: each text it gives, and each item of a
        // list of texts.
        use yaml::Value;
        let mut carried: Vec<(String, String)> = Vec::new();
        if let Ok(mut documents) = yaml::parse(board)
            && let Some((_, Value::Map(fields))) = documents.pop()
        {
            for (key, value) in fields {
                match value {
                    Value::Scalar(text) => carried.push((key, text)),
                    Value::List(items) => {
                        carried.extend(items.into_iter().filter_map(|item| match item {
                            Value::Scalar(text) => Some((key.clone(), text)),
                            _ => None,
                        }))
                    }
                    Value::Map(_) => {}
                }
            }
        }
        self.boards
            .iter()
            .filter(|need| !carried.contains(need))
            .map(|(key, value)| {
                format!(
                    "{} needs {BOARD} {key}: {value}, which this board does not carry",
                    self.name
                )
            })
            .collect()
    }
}

/// The bytes `<key>=<value>` gives, for `memory` or `ring`: a whole number
/// of KiB, MiB or GiB, more than none; a refusal names the key.
fn memory(key: &str, value: &str) -> Result<u64, String> {
    UNITS
        .iter()
        .find_map(|(unit, bytes)| {
            let count: u64 = value.strip_suffix(unit)?.parse().ok()?;
            count.checked_mul(*bytes).filter(|&total| total > 0)
        })
        .ok_or_else(|| format!("{key}={value} isn't a size, such as 256MiB"))
}

/// `bytes` as `memory=` gives it, in the largest unit that holds it whole.
pub fn size(bytes: u64) -> String {
    UNITS
        .iter()
        .find(|(_, unit)| bytes.is_multiple_of(*unit))
        .map_or(format!("{}KiB", bytes.div_ceil(1 << 10)), |(name, unit)| {
            format!("{}{name}", bytes / unit)
        })
}

/// The microseconds of each [`CPU_PERIOD`] `cpu=<value>` gives: CPUs, a
/// decimal of at most two places, at least 0.01, the least `cpu.max` takes.
fn cpu(value: &str) -> Result<u64, String> {
    let wrong = || format!("cpu={value} isn't a number of CPUs, such as 0.5 or 2");
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    if whole.is_empty() || fraction.len() > 2 || (value.contains('.') && fraction.is_empty()) {
        return Err(wrong());
    }
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(whole) || !digits(fraction) {
        return Err(wrong());
    }
    let whole: u64 = whole.parse().map_err(|_| wrong())?;
    let hundredths: u64 = format!("{fraction:0<2}").parse().map_err(|_| wrong())?;
    whole
        .checked_mul(100)
        .and_then(|cpus| cpus.checked_add(hundredths))
        .filter(|&hundredths| hundredths > 0)
        .and_then(|hundredths| hundredths.checked_mul(CPU_PERIOD / 100))
        .ok_or_else(wrong)
}

/// `quota` as `cpu=` gives it, in CPUs.
pub fn cpus(quota: u64) -> String {
    let hundredths = quota / (CPU_PERIOD / 100);
    match hundredths % 100 {
        0 => format!("{}", hundredths / 100),
        part if part.is_multiple_of(10) => format!("{}.{}", hundredths / 100, part / 10),
        part => format!("{}.{part:02}", hundredths / 100),
    }
}

/// Where the signed image keeps the declarations, one file each.
pub const DIR: &str = "/etc/plugins";

/// A declaration's file in a program's folder in the source.
pub const FILE: &str = "declaration.yaml";

/// A declaration's file beside it for the same program as another user:
/// `<role>.declaration.yaml`.
pub const ROLE: &str = ".declaration.yaml";

/// The program a declaration's file in [`DIR`], or an extension's
/// `plugins/`, declares: its name, `<name>.yaml`; none for another file.
pub fn named(file: &str) -> Option<&str> {
    file.strip_suffix(".yaml").filter(|name| !name.is_empty())
}

/// A duration as a declaration gives one, `1h`, `30m` or `90s`, in seconds.
fn seconds(text: &str) -> Option<u64> {
    let (number, unit) = text.split_at(text.len().checked_sub(1)?);
    let number: u64 = number.parse().ok()?;
    match unit {
        "h" => number.checked_mul(3600),
        "m" => number.checked_mul(60),
        "s" => Some(number),
        _ => None,
    }
}

/// Seconds as a declaration writes them: whole hours, minutes or seconds.
fn duration(seconds: u64) -> String {
    match seconds {
        s if s > 0 && s.is_multiple_of(3600) => format!("{}h", s / 3600),
        s if s > 0 && s.is_multiple_of(60) => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}
