// SPDX-License-Identifier: MPL-2.0

//! The Node tab: what the node is and how it's doing, from the store.

use std::{collections::BTreeMap, time::Instant};

use store::{Condition, Key};

use screen::{Line, Style};

use crate::Row;

/// The node's name, and whether it's ready: the line atop the node's own
/// console.
pub fn title(
    rows: &BTreeMap<Key, Row>,
    conditions: &BTreeMap<(String, String), (Condition, Option<Instant>)>,
) -> Line {
    let hostname = State(rows)
        .field(
            "network",
            "network.Hostname.v1.state",
            "default",
            "hostname",
        )
        .unwrap_or_else(|| "node".to_owned());
    let ready = conditions
        .get(&("node".to_owned(), "ready".to_owned()))
        .map(|(condition, _)| condition);
    let mut title = Line::default();
    title.push(Style::Bold, &format!(" {hostname}  "));
    // In install mode, "not ready" is no fault: the node waits for its
    // install, and the title says where and how to know it's this one.
    let state = State(rows);
    if state
        .field(config::NAMESPACE, config::SAVED, config::ONLY, "why")
        .is_some()
    {
        title.push(Style::Accent, "◌ waiting to be installed");
        if let Some(address) = address(&state) {
            title.push(Style::Plain, &format!(" at {address}"));
        }
        if let Some(code) = state.field("api", "api.Install.v1.state", "default", "code") {
            title.push(Style::Plain, &format!("  ·  code {code}"));
        }
        return title;
    }
    match ready {
        Some(ready) if ready.status => title.push(Style::Good, "● ready"),
        Some(ready) => title.push(Style::Warn, &format!("○ not ready: {}", ready.reason)),
        None => title.push(Style::Dim, "○ starting"),
    }
    title
}

/// The tab's lines, from the store's `rows` and `conditions` as the
/// browser keeps them.
pub fn lines(
    rows: &BTreeMap<Key, Row>,
    conditions: &BTreeMap<(String, String), (Condition, Option<Instant>)>,
    columns: usize,
) -> Vec<Line> {
    let state = State(rows);
    let mut lines = Vec::new();

    // Install mode: no applied config, so the node waits to be installed,
    // and says how.
    if let Some(why) = state.field(config::NAMESPACE, config::SAVED, config::ONLY, "why") {
        lines.extend(install(&state, &why));
        lines.push(Line::default());
    }

    // A line for each record of every type whose schema marks it for
    // one, as its system says to show it.
    let marked = crate::marked::node_lines(rows);
    if !marked.is_empty() {
        lines.extend(marked);
        lines.push(Line::default());
    }
    // What each system needs of the machine, as each publishes it.
    let needs = prerequisites(&state);
    if !needs.is_empty() {
        lines.extend(needs);
        lines.push(Line::default());
    }

    // Every condition but the roll-up above.
    lines.push(Line::of(Style::Bold, " Conditions"));
    let mut chips = Vec::new();
    for ((namespace, name), (condition, _)) in conditions {
        if (namespace.as_str(), name.as_str()) == ("node", "ready") {
            continue;
        }
        let (style, mark) = if condition.status {
            (Style::Good, "✓")
        } else {
            (Style::Bad, "✗")
        };
        chips.push(vec![
            (style, format!(" {mark} ")),
            (Style::Plain, format!("{namespace}/{name} ")),
        ]);
    }
    lines.extend(wrap(chips, columns));
    // What each unmet one was judged from, as it says.
    for ((namespace, name), (condition, _)) in conditions {
        if condition.status
            || condition.source.is_empty()
            || (namespace.as_str(), name.as_str()) == ("node", "ready")
        {
            continue;
        }
        lines.push(Line::of(
            Style::Dim,
            &format!(
                "   {namespace}/{name}, judged from {}",
                condition.source.join(", ")
            ),
        ));
    }
    lines.push(Line::default());

    // The programs init keeps running, by layer, from the bottom up, as
    // the node publishes its systems.
    lines.push(Line::of(Style::Bold, " Programs"));
    let mut placed: Vec<(String, String, String)> = Vec::new();
    for (system, spec) in state.all("node", "node.System.v1.state") {
        let layer = field(spec, "layer").unwrap_or_default();
        for program in field(spec, "programs").unwrap_or_default().split(',') {
            placed.push((layer.clone(), system.clone(), program.to_owned()));
        }
    }
    let programs = state.all("node", "node.Program.v1.state");
    for layer in [
        "security", "machine", "control", "service", "access", "test",
    ] {
        let mut chips = vec![vec![(Style::Dim, format!(" {layer:<9}"))]];
        // Each layer's programs in alphabetical order, as they are shown.
        let mut programs: Vec<_> = programs
            .iter()
            .map(|(name, spec)| {
                let system = placed
                    .iter()
                    .find(|(_, _, program)| program == name)
                    .map_or(name.as_str(), |(_, system, _)| system.as_str());
                let shown = if system == name {
                    name.clone()
                } else {
                    format!("{system}/{name}")
                };
                (shown, name, spec)
            })
            .collect();
        programs.sort();
        for (_, name, spec) in programs {
            let Some((_, system, _)) = placed
                .iter()
                .find(|(l, _, program)| l == layer && program == name)
            else {
                continue;
            };
            let running = field(spec, "state").as_deref() == Some("running");
            let restarts = field(spec, "restarts").unwrap_or_default();
            let style = if running { Style::Good } else { Style::Warn };
            let shown = if system == name {
                name.clone()
            } else {
                format!("{system}/{name}")
            };
            let mut chip = vec![
                (style, format!(" {} ", if running { "●" } else { "○" })),
                (Style::Plain, shown),
            ];
            if restarts != "0" && !restarts.is_empty() {
                chip.push((Style::Dim, format!(" ↻{restarts}")));
            }
            chip.push((Style::Plain, " ".to_owned()));
            chips.push(chip);
        }
        if chips.len() > 1 {
            lines.extend(wrap(chips, columns));
        }
    }
    lines
}

/// What install mode says: why the node has no config, and how to install
/// it, from a computer that holds the organization's release, onto one of
/// its disks, named as udev's `by-id` does.
/// The node's first address off loopback, as the network publishes it.
fn address(state: &State) -> Option<String> {
    state
        .all("network", "network.Address.v1.state")
        .into_iter()
        .map(|(id, _)| id)
        .filter(|id| !id.starts_with("lo:"))
        .find_map(|id| Some(id.split_once(':')?.1.split('/').next()?.to_owned()))
}

fn install(state: &State, why: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut line = label("Install");
    line.push(Style::Warn, &format!("waiting to be installed: {why}"));
    lines.push(line);
    let address = address(state);
    let holding: Vec<String> = state
        .get("install", "install.Install.v1.state", "default")
        .map(|spec| fields(spec, "holds"))
        .unwrap_or_default();
    let mut disks: Vec<String> = state
        .all("storage", "storage.Disk.v1.state")
        .into_iter()
        .filter_map(|(id, spec)| {
            let size = field(spec, "size")?.parse::<u64>().ok()?;
            let by_id = field(spec, "by-id").unwrap_or_else(|| id.clone());
            // One that holds a node, as the install plugin says: installing
            // there erases it, once confirmed.
            let holds = holding.iter().any(|held| held == &by_id);
            // Named as install takes it, the kernel's short name.
            let name = id;
            let note = if holds {
                "; holds a node, erased if confirmed"
            } else {
                ""
            };
            Some(format!("{name} ({}{note})", bytes(size)))
        })
        .collect();
    disks.sort();
    let mut command = label("");
    match &address {
        Some(address) => command.push(
            Style::Accent,
            &format!(
                concat!(
                    env!("CLI"),
                    " node install --node {address} <release> [disk]"
                ),
                address = address
            ),
        ),
        None => command.push(Style::Dim, "waiting for an address from DHCP"),
    }
    lines.push(command);
    let mut code = label("");
    match state.field("api", "api.Install.v1.state", "default", "code") {
        Some(value) => {
            code.push(
                Style::Plain,
                concat!("approve when ", env!("CLI"), " shows the code "),
            );
            code.push(Style::Bold, &value);
        }
        None => code.push(Style::Dim, "waiting for the API to take the install"),
    }
    lines.push(code);
    // How an install that came is going: the API's count of what came,
    // then the install plugin's phase.
    let received = state
        .field("api", "api.Install.v1.state", "default", "received")
        .and_then(|bytes| bytes.parse::<u64>().ok());
    let install = |name: &str| state.field("install", "install.Install.v1.state", "default", name);
    // While an install comes in, a refusal is the last one's: what's
    // coming is the news, until the install plugin takes it up.
    let receiving = state
        .field("api", "api.Install.v1.state", "default", "receiving")
        .as_deref()
        == Some("true");
    let phase = install("phase").filter(|phase| !(receiving && phase == "failed"));
    let (style, said) = match phase.as_deref() {
        Some("checking") => (
            Style::Plain,
            "checking the release, its first config and identity".to_owned(),
        ),
        Some("writing") => (
            Style::Plain,
            format!(
                "writing the node to {}",
                install("disk").unwrap_or_default()
            ),
        ),
        Some("done") => (Style::Good, "written: rebooting into it".to_owned()),
        Some("failed") => (
            Style::Bad,
            format!("refused: {}", install("reason").unwrap_or_default()),
        ),
        _ => match received {
            Some(bytes) => (
                Style::Plain,
                format!("receiving the release: {}", self::bytes(bytes)),
            ),
            None => (Style::Dim, String::new()),
        },
    };
    if !said.is_empty() {
        let mut line = label("");
        line.push(style, &said);
        lines.push(line);
    }
    for disk in disks {
        let mut line = label("");
        line.push(Style::Plain, &disk);
        lines.push(line);
    }
    lines.extend(prerequisites(state));
    lines
}

/// What each system needs of the machine to be installed on it, as each
/// publishes it: ✓ what holds, ✗ what doesn't and why, red where the
/// install is refused without it.
fn prerequisites(state: &State) -> Vec<Line> {
    let checks = config::prerequisite::collections(state.0.values().map(|row| &row.record));
    // An archived snapshot without any schemas can still be displayed.
    // This compatibility path has no place in an install decision.
    let legacy = !state.0.keys().any(|key| key.r#type.ends_with(".schema"));
    let mut found: Vec<(String, &[u8])> = state
        .0
        .values()
        .map(|row| &row.record)
        .filter(|record| {
            checks.contains(&record.key.collection())
                || (legacy
                    && record.key.r#type == config::prerequisite::r#type(&record.key.namespace))
        })
        .map(|record| {
            (
                format!("{}/{}", record.key.namespace, record.key.id),
                record.spec.as_slice(),
            )
        })
        .collect();
    if found.is_empty() {
        return Vec::new();
    }
    found.sort();
    let mut lines = vec![label("Needs")];
    lines[0].push(Style::Dim, "what each system needs of this machine");
    for (name, spec) in found {
        let holds = field(spec, "holds").as_deref() == Some("true");
        let needed = field(spec, "needed").as_deref() != Some("no");
        let description = field(spec, "description").unwrap_or_default();
        let mut line = label("");
        if holds {
            line.push(Style::Good, "✓ ");
            line.push(Style::Plain, &name);
            line.push(Style::Dim, &format!("  {description}"));
        } else {
            let style = if needed { Style::Bad } else { Style::Warn };
            line.push(style, "✗ ");
            line.push(style, &name);
            line.push(Style::Dim, &format!("  {description}"));
            let why = field(spec, "why").unwrap_or_default();
            let what = if needed {
                format!(": {why}; install is refused without it")
            } else {
                format!(": {why}")
            };
            line.push(style, &what);
        }
        lines.push(line);
    }
    lines
}

/// `chips`, runs of styled text each kept whole, laid out in lines no
/// wider than `columns`.
pub(crate) fn wrap(chips: Vec<Vec<(Style, String)>>, columns: usize) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut line = Line::of(Style::Plain, " ");
    let mut width = 1;
    for chip in chips {
        let chip_width: usize = chip.iter().map(|(_, text)| text.chars().count()).sum();
        if width > 1 && width + chip_width > columns {
            lines.push(std::mem::replace(&mut line, Line::of(Style::Plain, " ")));
            width = 1;
        }
        for (style, text) in chip {
            line.push(style, &text);
        }
        width += chip_width;
    }
    lines.push(line);
    lines
}

/// The store's records, read by namespace, type and ID.
struct State<'a>(&'a BTreeMap<Key, Row>);

impl State<'_> {
    fn get(&self, namespace: &str, r#type: &str, id: &str) -> Option<&[u8]> {
        self.0
            .get(&Key::new(namespace, r#type, id))
            .map(|row| row.record.spec.as_slice())
    }

    fn field(&self, namespace: &str, r#type: &str, id: &str, name: &str) -> Option<String> {
        field(self.get(namespace, r#type, id)?, name)
    }

    /// Every record of a type, by ID.
    fn all(&self, namespace: &str, r#type: &str) -> Vec<(String, &[u8])> {
        self.0
            .values()
            .map(|row| &row.record)
            .filter(|record| record.key.namespace == namespace && record.key.r#type == r#type)
            .map(|record| (record.key.id.clone(), record.spec.as_slice()))
            .collect()
    }
}

/// The first `name=` line's value in an observed spec.
fn field(spec: &[u8], name: &str) -> Option<String> {
    fields(spec, name).into_iter().next()
}

/// Every `name=` line's value in an observed spec.
fn fields(spec: &[u8], name: &str) -> Vec<String> {
    crate::values(spec, name)
}

/// A line with `name` in the label column.
fn label(name: &str) -> Line {
    Line::of(Style::Dim, &format!(" {name:<10}"))
}

/// Bytes in the largest binary unit that keeps them over 1.
pub fn bytes(n: u64) -> String {
    let units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut size = n as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < units.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    format!("{size:.0} {}", units[unit])
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::Instant;

    use store::{Phase, Record};

    use super::*;

    /// What a field reads in a record, pinned before the readers went
    /// through the store's reading: one value, every value, its cause, and
    /// a memory's `source=` field, which isn't its cause.
    /// A text a record keeps, with line breaks, is one value: a `key=` line
    /// inside it is the text's, never the record's field.
    #[test]
    fn a_kept_text_holds_no_fields() {
        let stall: &[u8] = b"time: 1\nbefore: |\n  rx_packets=1\n  time=2\nsource: kernel\n";
        assert_eq!(field(stall, "rx_packets"), None);
        assert_eq!(fields(stall, "time"), ["1"]);
        assert_eq!(field(stall, "source").as_deref(), Some("kernel"));
    }

    /// The cause is the `source` field: a memory's own `acquired` is a
    /// field like any, and a record with no `source` has no cause.
    #[test]
    fn the_cause_is_the_source_field() {
        let memory: &[u8] = b"kind: semantic\nacquired: taught\nthen: x\n";
        assert_eq!(fields(memory, "acquired"), ["taught"]);
        assert_eq!(store::Read::of(memory).source(), None);
        let link: &[u8] = b"up: true\nsource: network/network.Link.v1.configuration/eth0\n";
        assert_eq!(
            store::Read::of(link).source(),
            Some("network/network.Link.v1.configuration/eth0")
        );
    }

    #[test]
    fn a_records_fields_read_as_they_did() {
        let link: &[u8] = b"up: true\nmtu: 1500\nnameservers:\n  - 1.1.1.1\n  - 8.8.8.8\nsource: network/network.Link.v1.configuration/eth0\n";
        assert_eq!(field(link, "up").as_deref(), Some("true"));
        assert_eq!(fields(link, "nameservers"), ["1.1.1.1", "8.8.8.8"]);
        assert_eq!(
            field(link, "source").as_deref(),
            Some("network/network.Link.v1.configuration/eth0")
        );
        assert_eq!(field(link, "absent"), None);
        let memory: &[u8] = b"kind: semantic\nsource: taught\nthen: Put it back.\nagent: helper\n";
        assert_eq!(field(memory, "source").as_deref(), Some("taught"));
        assert_eq!(fields(memory, "agent"), ["helper"]);
    }

    pub(crate) fn row(namespace: &str, r#type: &str, id: &str, spec: &str) -> (Key, Row) {
        let key = Key::new(namespace, r#type, id);
        let record = Record {
            key: key.clone(),
            version: 1,
            spec: spec.as_bytes().to_vec(),
            phase: Phase::Active,
            finalizers: Vec::new(),
        };
        (
            key,
            Row {
                record,
                changed: None,
            },
        )
    }

    #[test]
    fn install_mode_reads_as_waiting_not_as_a_fault() {
        let rows: BTreeMap<Key, Row> = [
            row(
                config::NAMESPACE,
                config::SAVED,
                config::ONLY,
                "why: no state partition is open\n",
            ),
            row(
                "network",
                "network.Address.v1.state",
                "eth4:192.168.1.75/24",
                "",
            ),
            row(
                "api",
                "api.Install.v1.state",
                "default",
                "code: ABCD-EFGH-IJKL-MNOP\n",
            ),
        ]
        .into_iter()
        .collect();
        let not_ready = Condition {
            namespace: "node".to_owned(),
            name: "ready".to_owned(),
            status: false,
            reason: "network/accepted isn't met".to_owned(),
            since: String::new(),
            source: Vec::new(),
        };
        let conditions = [(
            ("node".to_owned(), "ready".to_owned()),
            (not_ready, Some(Instant::now())),
        )]
        .into_iter()
        .collect();
        assert_eq!(
            title(&rows, &conditions).text(),
            " node  ◌ waiting to be installed at 192.168.1.75  ·  code ABCD-EFGH-IJKL-MNOP"
        );
    }

    #[test]
    fn an_upgrade_that_went_back_says_why() {
        // As the boot plugin marks its tries' schema.
        const TRY: &str = "class: state\nline: Upgrade\ntype: map\nfields:\n  - name: phase\n    type: text\n    shown: yes\n    good: committed\n    bad: went-back,failed\n    description: how it went\n  - name: why\n    type: text\n    shown: yes\n    description: what it waits on\n  - name: last-seen\n    type: text\n    shown: yes\n    description: when it last said\n";
        let schema = || row("boot", "boot.Try.v1.state.schema", config::ONLY, TRY);
        let rows: BTreeMap<Key, Row> = [
            schema(),
            row("boot", "boot.Slot.v1.state", "A", "booted: true\ncommitted: true\n"),
            row(
                "boot",
                "boot.Try.v1.state",
                "B",
                "phase: went-back\nwhy: its plugins inference running\nlast-seen: 2026-12-15T16:20:00Z\n",
            ),
        ]
        .into_iter()
        .collect();
        let said: Vec<String> = lines(&rows, &BTreeMap::new(), 200)
            .iter()
            .map(Line::text)
            .collect();
        assert!(
            said.contains(
                &" Upgrade    B  ✗ phase went-back  why its plugins inference running  last-seen 2026-12-15T16:20:00Z"
                    .to_owned()
            ),
            "{said:?}"
        );
        let rows: BTreeMap<Key, Row> = [
            schema(),
            row(
                "boot",
                "boot.Try.v1.state",
                "B",
                "phase: failed\nwhy: node/running\n",
            ),
        ]
        .into_iter()
        .collect();
        let said: Vec<String> = lines(&rows, &BTreeMap::new(), 200)
            .iter()
            .map(Line::text)
            .collect();
        assert!(said.contains(&" Upgrade    B  ✗ phase failed  why node/running".to_owned()));
    }

    #[test]
    fn the_node_displays_only_declared_checks_in_a_live_catalog() {
        let rows = [
            row(
                "lab",
                "lab.Test.v1.condition.schema",
                "default",
                "class: state\nprerequisite: yes\n",
            ),
            row("lab", "lab.Test.v1.condition", "real", "holds: true\n"),
            row(
                "lab",
                "lab.Prerequisite.v1.state",
                "decoy",
                "holds: false\nneeded: yes\n",
            ),
        ]
        .into_iter()
        .collect();
        let shown = prerequisites(&State(&rows))
            .iter()
            .map(Line::text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(shown.contains("lab/real"));
        assert!(!shown.contains("decoy"));
    }

    #[test]
    fn each_system_says_what_it_needs_of_the_machine() {
        let rows: BTreeMap<Key, Row> = [
            row(
                "trust",
                "trust.Prerequisite.v1.condition",
                "tpm",
                "holds: true\ndescription: a TPM 2.0 that answers\nneeded: yes\n",
            ),
            row(
                "boot",
                "boot.Prerequisite.v1.condition",
                "secure-boot",
                "holds: false\nwhy: the firmware has it off\ndescription: Secure Boot on\nneeded: no\n",
            ),
            row(
                "storage",
                "storage.Prerequisite.v1.condition",
                "install-disk",
                "holds: false\nwhy: only the stick it booted from\ndescription: a disk to install on\nneeded: yes\n",
            ),
            // Another type of the namespace's isn't one.
            row("trust", "trust.Recovery.v1.state", "default", "holds: false\n"),
        ]
        .into_iter()
        .collect();
        let said: Vec<String> = prerequisites(&State(&rows))
            .iter()
            .map(Line::text)
            .collect();
        assert_eq!(
            said,
            [
                " Needs     what each system needs of this machine",
                "           ✗ boot/secure-boot  Secure Boot on: the firmware has it off",
                "           ✗ storage/install-disk  a disk to install on: only the stick it booted from; install is refused without it",
                "           ✓ trust/tpm  a TPM 2.0 that answers",
            ]
        );
    }
}
