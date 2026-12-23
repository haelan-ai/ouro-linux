// SPDX-License-Identifier: MPL-2.0

//! Keep console expectations with their checks. A missing line can reveal a
//! failure before the API starts or after it stops.

use crate::image::{HOLDOUT, ORPHANS, STATE};

/// What the first boot's console must show of a program's network fence:
/// a port its declaration doesn't name, which Landlock refuses.
pub(super) const FENCE_STEPS: [&str; 1] =
    ["fence: binding tcp/8081, which its declaration doesn't name, was refused"];

pub(super) const RECONNECTED: &str =
    "reach-signaler: connected again after reach bound its socket anew";

/// What the first boot's console must show of the reach fence: three
/// programs of one user, the fence refusing what its reach and scopes
/// leave out, and allowing what they name.
pub(super) const REACH_STEPS: [&str; 11] = [
    "init: reach-caller reaches nowhere, which this image doesn't carry: nothing to reach",
    "reach: connecting to its own socket was allowed",
    "reach-caller: connecting to a folder not in its reach was refused",
    "reach-caller: binding in another program's folder was refused: read-only in its namespace",
    "reach-caller: signaling another domain was refused",
    "reach-caller: connecting to another domain's abstract socket was refused",
    "reach-signaler: connecting to a folder in its reach was allowed",
    "reach-signaler: signaled another domain",
    "reach: a signal from another domain arrived",
    "reach: bound its socket anew",
    RECONNECTED,
];

/// Once the disks are open, init locks the keys. The TPM must refuse
/// them to a program started after the lock.
pub(super) const LOCK_STEPS: [&str; 5] = [
    "init: locked the disk keys (PCR 15) until the next boot",
    "unseal: the TPM refused the state partition's key after the lock",
    "unseal: the TPM refused the pki partition's key after the lock",
    "volumes: the node booted from vda",
    "unseal: the disk group reads /dev/vda and may not write it",
];

/// What the first boot's console must show of the fixture extension's
/// programs: init starting the one the image declares,
/// from the extension, and refusing the one it hasn't.
pub(super) const EXTENSION_STEPS: [&str; 3] = [
    "init: started /extensions/fixture/bin/resident as ",
    "resident: running from the fixture extension",
    "init: extension fixture brings stranger, which the image doesn't declare; it doesn't start",
];

/// What the first boot's console must show of break-glass recovery: the
/// phrase made, a wrong one refused, after a rotation the old one refused
/// and the rotated one opening recovery and replaced, and the used one
/// dead.
pub(super) const RECOVERY_STEPS: [&str; 6] = [
    "trust: made the break-glass recovery phrase",
    "recovery: a wrong phrase was refused",
    "recovery: after a rotation, the old phrase was refused",
    "recovery: the rotated phrase opened recovery",
    "recovery: the phrase opened recovery, and a new one waits to be fetched",
    "recovery: the used phrase no longer works",
];

/// What the second boot's console must show: configd loading the saved
/// config, the source stand-in standing aside, the fixture extension's
/// flipped byte read as an I/O error, the hostname the saved expression
/// gives, from slot A, and then the upgrade the host sends over
/// apid, whose fixture isn't the one its image pins, installed as slot
/// B, that fixture written to `extensions-b`, the one not in use, and the
/// reboot into it.
pub(super) const REBOOT_STEPS: [&str; 12] = [
    "config: loaded config generation ",
    "reboot: configd loaded the saved config",
    "reboot: a flipped byte in the fixture extension's data reads as an I/O error, and its check still reads, from extensions-a",
    "reboot: this boot came from slot A's entry",
    "reboot: the hostname is node-1073741824 again, from the saved expression",
    "state: receiving an upgrade of ",
    "state: receiving the extension fixture, ",
    "state: the upgrade is staged for the boot plugin",
    "boot: wrote extension fixture to extensions-b",
    "boot: booting slot B once, the release admin asked for",
    "init: SIGINT from ",
    "init: unmounted /proc",
];

/// What the third boot's console must show: slot B booted once, on trial,
/// with the upgrade whose fixture isn't the one its image pins, so on
/// neither extensions partition: it never opens, so the slot never
/// commits, and the node goes back to slot A.
pub(super) const MISMATCHED_STEPS: [&str; 10] = [
    "reboot: this boot came from slot B's entry",
    "volumes: opening extension fixture failed: no extensions partition holds the image the boot image pins",
    "reboot: the fixture extension didn't open: no extensions partition holds the image the boot image pins",
    "reboot: slot A is committed",
    "config: protecting shared state during trial of slot B",
    "boot: slot B did not pass its trial",
    "the extensions its image pins aren't all mounted",
    "going back to slot A",
    "config: recorded the rollback without replacing shared state",
    "init: SIGINT from ",
];

/// What the fourth boot's console must show: back on slot A, still
/// committed, with the fixture from the untouched `extensions-a`, and then
/// the host's upgrade again, with the fixture its image pins and the
/// extension `visitor` the organization added, to `extensions-b` and
/// slot B.
pub(super) const BACK_STEPS: [&str; 8] = [
    "reboot: a flipped byte in the fixture extension's data reads as an I/O error, and its check still reads, from extensions-a",
    "reboot: this boot came from slot A's entry",
    "reboot: slot A is committed",
    "state: receiving the extension fixture, ",
    "boot: wrote extension fixture to extensions-b",
    "state: receiving the extension visitor, ",
    "boot: wrote extension visitor to extensions-b",
    "boot: booting slot B once, the release admin asked for",
];

/// What upgrade's fourth boot must show: slot B booted once, on trial,
/// the fixture its image pins mounted from `extensions-b`, its programs
/// running, the plugin the added extension `visitor` declares started
/// from it, committed, and the host's reboot over apid.
pub(super) const UPGRADE_STEPS: [&str; 8] = [
    "reboot: the fixture extension is the upgrade's, from extensions-b, and reads whole",
    "reboot: this boot came from slot B's entry",
    "init: started /extensions/visitor/bin/visitor as ",
    "resident: running from the visitor extension",
    "reboot: the hostname is node-1073741824 again, from the saved expression",
    "boot: slot B works; committed it",
    "node: admin asked for node.Reboot.v1.action/",
    "init: SIGINT from ",
];

/// What replay's first boot must show: config loading the saved config,
/// the source stand-in standing aside, the fixture extension's flipped
/// byte read as an I/O error, the hostname the saved expression gives,
/// from slot A, and the host's reboot over apid.
pub(super) const REPLAY_STEPS: [&str; 8] = [
    "config: loaded config generation ",
    "reboot: configd loaded the saved config",
    "reboot: a flipped byte in the fixture extension's data reads as an I/O error, and its check still reads, from extensions-a",
    "reboot: this boot came from slot A's entry",
    "reboot: the hostname is node-1073741824 again, from the saved expression",
    "node: admin asked for node.Reboot.v1.action/",
    "init: SIGINT from ",
    "init: unmounted /proc",
];

/// What a boot on slot A must show that ends with the host's reboot.
pub(super) const REPLAYED_STEPS: [&str; 4] = [
    "reboot: this boot came from slot A's entry",
    "node: admin asked for node.Reboot.v1.action/",
    "init: SIGINT from ",
    "init: unmounted /proc",
];

/// What a boot back on slot A must show: from slot A, still committed.
pub(super) const ON_A_STEPS: [&str; 2] = [
    "reboot: this boot came from slot A's entry",
    "reboot: slot A is committed",
];

/// What rollback's first boot must show: on slot A, committed, the host's
/// upgrade to the broken image installed as slot B, and the reboot into it.
pub(super) const TO_BROKEN_STEPS: [&str; 6] = [
    "reboot: this boot came from slot A's entry",
    "reboot: slot A is committed",
    "state: receiving an upgrade of ",
    "state: the upgrade is staged for the boot plugin",
    "boot: booting slot B once, the release admin asked for",
    "init: SIGINT from ",
];

/// What the sixth boot's console must show: the broken image, booted once
/// from slot A, panicking.
pub(super) const BROKEN_STEPS: [&str; 2] = ["Kernel panic", "No working init found"];

/// What tamper's first boot must show: on slot A, committed, under Secure
/// Boot, the host's tampered upgrade refused, and its forged one installed
/// as slot B, its fixture written to `extensions-b`.
pub(super) const TAMPER_STEPS: [&str; 10] = [
    "boot: Secure Boot is on",
    "reboot: a flipped byte in the fixture extension's data reads as an I/O error, and its check still reads, from extensions-a",
    "reboot: this boot came from slot A's entry",
    "reboot: slot A is committed",
    "boot: refused the upgrade: release dev-",
    "boot: the upgrade is release forged, which the release key signed",
    "boot: wrote extension fixture to extensions-b",
    "boot: booting slot B once, the release admin asked for",
    "init: SIGINT from ",
    "init: unmounted /proc",
];

/// What tamper's second boot must show: the firmware refusing slot B,
/// whose signature no longer matches, and starting slot A instead, still
/// committed, with the fixture from the untouched `extensions-a`; then the
/// host's reboot over apid.
pub(super) const TAMPERED_STEPS: [&str; 8] = [
    "Access Denied",
    "reboot: a flipped byte in the fixture extension's data reads as an I/O error, and its check still reads, from extensions-a",
    "reboot: this boot came from slot A's entry",
    "reboot: slot A is committed",
    "node: admin asked for node.Reboot.v1.action/",
    "by admin, node.Reboot.v1.action/",
    "init: SIGINT from ",
    "init: unmounted /proc",
];

/// What the ninth boot's console must show: Secure Boot off, and the
/// node refused its own partitions' keys, and locked them all the same.
pub(super) const INSECURE_STEPS: [&str; 3] = [
    "boot: Secure Boot is off",
    "the PCRs don't match the policy",
    "init: locked the disk keys (PCR 15) until the next boot",
];

/// What the kernel prints as it finds the machine a server would be, and
/// what each says: the hardware through the firmware's ACPI tables, not a
/// device tree; every CPU; the NVMe disk; and lockdown, from KSPP's
/// hardening.
pub(super) const KERNEL_STEPS: [(&str, &str); 4] = [
    ("ACPI: Interpreter enabled", "the kernel using ACPI"),
    (
        "smp: Brought up 1 node, 4 CPUs",
        "the kernel bringing up 4 CPUs",
    ),
    ("nvme nvme0: ", "the kernel finding the NVMe disk"),
    (
        "Kernel is locked down from Kernel configuration",
        "the kernel locked down",
    ),
];

/// The lines the client prints, in order, when every step against the store
/// worked.
const CLIENT_STEPS: [&str; 74] = [
    "client: created fixture.Note.v1/first at version 1",
    "client: watch began with fixture.Note.v1/first",
    "client: updated fixture.Note.v1/first to version 2",
    "client: watch saw version 2",
    "client: update from version 1 refused: fixture.Note.v1/first has changed: it is at version 2",
    "client: mirror wrote HELLO",
    "client: mirror wrote GOODBYE",
    "client: input is deleting, held by mirror",
    "client: input deleted after mirror removed its output",
    "client: writing mirror's output refused: fixture.Output.v1/greeting is not this writer's to write: its type is unclaimed",
    "client: claiming mirror's output refused: user 1105 may not claim fixture.Output.v1: no declaration of that user names it (type=)",
    "client: storage published vda, size=805306368",
    "client: vda is /dev/vda, by-id virtio-test-disk, with a by-path name",
    "client: /dev/disk/by-id/virtio-test-disk leads to /dev/vda",
    "client: vda is a GPT: vda1 is boot, FAT labeled BOOT; vda2 is state, encrypted with LUKS2 and open as a volume; both linked under /dev/disk",
    "client: the fixture extension is mounted at /extensions/fixture from extensions-a through dm-verity; it reads back, and writing there is refused",
    "client: slot A is committed and booted, with Boot",
    "client: network published eth0, mac=52:54:00:12:34:56",
    "client: network published lo",
    "client: eth0 is up",
    "client: eth0 leased 10.0.2.15/24, router=10.0.2.2",
    "client: network published eth0:10.0.2.15/24 and lo:127.0.0.1/8",
    "client: eth0:10.0.2.15/24 traces to its lease, and the lease to network.Link.v1.configuration/eth0",
    "client: the network's rule reachable holds",
    "client: network published the Link schema, mtu 68 to 4294967295",
    "client: config rejected: spec.up: `maybe` is not true or false",
    "client: applied an MTU, an address and a route through config",
    "client: eth0's MTU is 1400, from config",
    "client: eth0:10.0.2.99/24 is on the link, from its own document",
    "client: 198.51.100.0/24 goes through 10.0.2.2 on eth0, the link the kernel picked",
    "client: the config reads back as network.Address.v1.configuration/lan, network.Link.v1.configuration/eth0, network.Link.v1.configuration/lo, network.Route.v1.configuration/documentation",
    "client: the address and the route were taken back out",
    "client: network published default:10.0.2.2 and 10.0.2.0/24:eth0",
    "client: the default route reaches 192.0.2.1 from 10.0.2.15",
    "client: resolv.conf has the lease's name server, 10.0.2.3",
    "client: config rejected: network requires reachable: a link the node has, up and not lo, with DHCP, or an Address and a Route to default through it",
    "client: the ended lease's address, route and name server were taken back out",
    "client: a new lease brought them back",
    "client: the hostname is node0, from the lease",
    "client: the hostname is node1, from config",
    "client: the hostname is node0 again without config",
    "client: node0 and node0.lan.test resolve to 10.0.2.15 through /etc/hosts",
    "client: resolved node.test to 10.1.2.3 through the resolver",
    "client: resolved node to 10.1.2.3 through the search domain test",
    "client: the clock stepped 30 s forward to 127.0.0.123's time and is synchronized",
    "client: a reference to nothing yet waits: network.Hostname.v1.configuration: spec.hostname: storage.Disk.v1.state/vdz is not there",
    "client: the hostname is node-805306368, from the disk, and the config keeps the expression",
    "client: a restarted program's state came back: orphans' is its start ",
    "client: init's programs are published: network is running, orphans settled after restarts",
    "client: the systems are published by layer: storage, with devices and volumes, in machine; trust in security",
    "client: process ",
    "client: init alone runs as root: its ",
    "client: init started resident from the fixture extension, as the user its stamp declares",
    "client: a new process appeared as /bin/orphans, child 100, and went once it ended",
    "client: the node is ready: network/online, network/resolvable, node/running, time/synchronized",
    "client: waiting for the host to change the machine",
    "client: eth0 lost its carrier",
    "client: the node is not ready: network/online: no link is up with a signal",
    "client: vda grew to 1073741824 bytes",
    "client: models grew to fill the disk",
    "client: the hostname followed the disk to node-1073741824",
    "client: eth0 got its carrier back",
    "client: every observed record traces to config or the kernel",
    "client: writing to /etc was refused: read-only file system",
    "client: writing to /dev/kmsg was refused: permission denied",
    "client: writing another program's paths in /run was refused: read-only in its own namespace",
    "client: Landlock refused a write the namespace allowed",
    "client: trying a recovery phrase was refused: only the console may",
    "client: asking for a reboot was refused: it declares no x:node.Reboot",
    "client: reading SecureBoot through trust was allowed: on",
    "client: setting a UEFI variable through trust was refused",
    "client: writing as another program's writer was refused",
    "client: IMA refused to run a program from memory",
    "client: done",
];

/// The watchdog, armed at start, and armed still through shutdown, so a
/// shutdown that hangs is restarted: init never says it disarmed it.
pub(super) const WATCHDOG_ARMED: &str = "init: armed the watchdog: 30 s";
pub(super) const WATCHDOG_DISARMED: &str = "init: disarmed the watchdog";

/// Checks the console for each step of a good boot, and returns the steps
/// it could not find.
pub(crate) fn check(console: &[String]) -> Vec<String> {
    // A kernel message can land at the end of a program's line, so a line
    // counts if it starts with what is wanted.
    let has = |want: &str| console.iter().any(|line| line.starts_with(want));
    let contains = |want: &str| console.iter().any(|line| line.contains(want));
    let after = |prefix: &str| -> Vec<&str> {
        console
            .iter()
            .filter_map(|line| line.strip_prefix(prefix))
            .collect()
    };
    let reaped = |pid: &str| {
        console
            .iter()
            .any(|line| line.starts_with(&format!("init: reaped {pid} (")))
    };
    let mut missing = Vec::new();

    if !has("init: / is read-only") {
        missing.push("init making / read-only".to_owned());
    }

    // Mounted: /proc/mounts lines read "<source> <target> <fstype> ...".
    for (fstype, target) in [
        ("proc", "/proc"),
        ("sysfs", "/sys"),
        ("devtmpfs", "/dev"),
        ("tmpfs", "/run"),
    ] {
        if !contains(&format!(" {target} {fstype} ")) {
            missing.push(format!("{fstype} mounted on {target}"));
        }
    }

    // Restarted: the orphans program ends at once, so init restarts it,
    // each time after a longer wait.
    let runs: Vec<&str> = after(&format!("init: started {ORPHANS} as "))
        .into_iter()
        .map(pid)
        .collect();
    if runs.len() < 3 {
        missing.push(format!("init starting {ORPHANS} at least 3 times"));
    }
    let waits: Vec<u64> = after(&format!("init: restarting {ORPHANS} in "))
        .iter()
        .filter_map(|rest| rest.strip_suffix(" ms")?.parse().ok())
        .collect();
    if waits.len() < 2 || !waits.is_sorted_by(|a, b| a < b) {
        missing.push(format!(
            "init restarting {ORPHANS} after longer and longer waits"
        ));
    }

    // Reaped: each run of the orphans program, and each child it left
    // behind. Those children were orphaned, so only init can have reaped
    // them. Some may still be running at shutdown, and end by signal.
    let orphans: Vec<&str> = after("orphans: started ")
        .iter()
        .flat_map(|rest| rest.trim_end_matches(", exiting").split_whitespace())
        .collect();
    if orphans.is_empty() {
        missing.push("the orphans program starting its children".to_owned());
    }
    for pid in runs.iter().chain(&orphans) {
        if !reaped(pid) {
            missing.push(format!("init reaping process {pid}"));
        }
    }

    // The store: stored serves it, and the client's steps against it all
    // worked, in order.
    if !has(&format!("state: serving the store on {}", store::SOCKET)) {
        missing.push("state serving the store".to_owned());
    }
    // At shutdown stored ends on SIGTERM, which it can only do if init
    // started it with signals unblocked.
    match after(&format!("init: started {STATE} as ")).first() {
        None => missing.push(format!("init starting {STATE}")),
        Some(rest) => {
            if !has(&format!("init: reaped {} (signal SIGTERM)", pid(rest))) {
                missing.push(format!("{STATE} ending on SIGTERM at shutdown"));
            }
        }
    }
    // Each step is looked for after the one before it. A kernel message can
    // land at the end of a line, so a step only has to start one.
    let mut from = 0;
    for step in CLIENT_STEPS {
        match console[from..]
            .iter()
            .position(|line| line.starts_with(step))
        {
            Some(at) => from += at + 1,
            None => missing.push(format!("the client printing \"{step}\"")),
        }
    }

    // Shutdown on request: the holdout asks for it, ignores SIGTERM, and
    // init has to kill it.
    match after(&format!("init: started {HOLDOUT} as "))
        .first()
        .map(|rest| pid(rest))
    {
        None => missing.push(format!("init starting {HOLDOUT}")),
        Some(holdout) => {
            if !has(&format!("init: SIGTERM from {holdout}, shutting down")) {
                missing.push(format!("init shutting down at the request of {HOLDOUT}"));
            }
            if !has(&format!("init: reaped {holdout} (signal SIGKILL)")) {
                missing.push(format!("init killing {HOLDOUT} after the grace period"));
            }
        }
    }
    if !has("init: no children left") {
        missing.push("init running out of children".to_owned());
    }

    // Shut down cleanly: unmounted in reverse order, then powered off.
    for target in ["/run", "/dev", "/sys", "/proc"] {
        if !has(&format!("init: unmounted {target}")) {
            missing.push(format!("{target} unmounted at shutdown"));
        }
    }
    if !contains("reboot: Power down") {
        missing.push("the kernel powering off".to_owned());
    }

    missing
}

/// The PID at the start of `text`. The kernel's own messages share the
/// console and can land in the middle of a program's line, after the PID.
fn pid(text: &str) -> &str {
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    &text[..end]
}
