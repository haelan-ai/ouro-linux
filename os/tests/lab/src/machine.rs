// SPDX-License-Identifier: MPL-2.0

//! A node on this computer, for development only, so it lives here and
//! not in cli, which is what an organization runs: an arm64 QEMU machine booting
//! from a disk `install` wrote, through UEFI firmware with Secure Boot,
//! with a TPM 2.0 (swtpm's), an NVMe data disk, a network card on QEMU's
//! own network, and a hardware watchdog, as a server has.
//!
//! Beside the disk, `<disk>.img`, are what makes it one machine: its
//! firmware's variables (`.vars`, which `cli node install` makes), its TPM's state
//! (`.tpm/`), its data disk (`.nvme`) and its monitor's socket
//! (`.monitor`). The firmware's code is the build's (`code.fd`), read-only.
//! It needs `qemu-system-aarch64` and `swtpm` (`brew install qemu swtpm`).

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// How large the NVMe data disk is.
const NVME_SIZE: u64 = 64 << 20;

/// The port apid listens on inside the machine.
const API_PORT: u16 = 50000;

/// The further ports `NODE_FORWARD` forwards to the machine, as QEMU's
/// `hostfwd` options: `<here>:<there>` pairs, TCP unless `udp/` leads one,
/// commas between them, such as `8080:80,udp/5353:53`, each from this
/// computer's loopback to the machine's own port.
fn forwards() -> Result<String, String> {
    let Ok(given) = std::env::var("NODE_FORWARD") else {
        return Ok(String::new());
    };
    let mut options = String::new();
    for pair in given
        .split(',')
        .map(str::trim)
        .filter(|pair| !pair.is_empty())
    {
        let (protocol, ports) = match pair.split_once('/') {
            Some((protocol @ ("tcp" | "udp"), ports)) => (protocol, ports),
            Some(_) => return Err(format!("NODE_FORWARD's {pair} isn't tcp/ or udp/")),
            None => ("tcp", pair),
        };
        let (here, there) = ports
            .split_once(':')
            .and_then(|(here, there)| Some((here.parse::<u16>().ok()?, there.parse::<u16>().ok()?)))
            .ok_or_else(|| format!("NODE_FORWARD's {pair} isn't <port here>:<port there>"))?;
        options.push_str(&format!(
            ",hostfwd={protocol}:127.0.0.1:{here}-10.0.2.15:{there}"
        ));
    }
    Ok(options)
}

/// The machine's QEMU, ready to boot from `disk`, with the firmware's code
/// `code`, and apid's port forwarded to `port` on this computer's loopback.
/// It starts the machine's TPM.
pub fn qemu(disk: &Path, code: &Path, port: u16) -> Result<Command, String> {
    // A monitor socket nothing answers on was left by a QEMU that was
    // killed; one that answers means this machine is running already.
    let socket = monitor(disk);
    if socket.exists() {
        if std::os::unix::net::UnixStream::connect(&socket).is_ok() {
            return Err(format!(
                "a machine is running already, with {}",
                socket.display()
            ));
        }
        fs::remove_file(&socket).map_err(|err| err.to_string())?;
    }
    let vars = disk.with_extension("vars");
    if !vars.exists() {
        return Err(format!(
            "{} has no firmware variables: install it first",
            disk.display()
        ));
    }
    let tpm = tpm(disk)?;
    // A data disk on NVMe, as servers have, beside the boot disk; blank,
    // and kept with it.
    let nvme = disk.with_extension("nvme");
    if !nvme.exists() {
        fs::File::create(&nvme)
            .and_then(|file| file.set_len(NVME_SIZE))
            .map_err(|err| format!("{}: {err}", nvme.display()))?;
    }

    // Its memory: what `<disk>.memory` beside the disk says, as a machine
    // keeps its own; else what `NODE_MEMORY` says, such as 6G for a model
    // of a few billion parameters; else 2 GB.
    let memory = fs::read_to_string(disk.with_extension("memory"))
        .map(|text| text.trim().to_owned())
        .or_else(|_| std::env::var("NODE_MEMORY"))
        .unwrap_or_else(|_| "2G".to_owned());
    let mut qemu = Command::new("qemu-system-aarch64");
    // Its real-time clock: where `<disk>.rtc` says it starts, such as
    // 1970-01-01 for a board whose clock has no battery; else the host's.
    if let Ok(base) = fs::read_to_string(disk.with_extension("rtc")) {
        qemu.args(["-rtc", &format!("base={}", base.trim())]);
    }
    // An image handed to the firmware, as a network boot does, beside
    // the disk as `<disk>.kernel`: it boots that, from no partition.
    let kernel = disk.with_extension("kernel");
    if kernel.exists() {
        qemu.arg("-kernel").arg(&kernel);
    }
    qemu.args(["-machine", "virt,acpi=on", "-smp", "4", "-m", &memory])
        .args(accelerator())
        // The firmware's code, read-only, and its variables, writable, kept
        // beside the disk as a machine keeps them in its flash.
        .arg("-drive")
        .arg(format!("if=pflash,format=raw,readonly=on,file={}", code.display()))
        .arg("-drive")
        .arg(format!("if=pflash,format=raw,file={}", vars.display()))
        .arg("-drive")
        .arg(format!("if=none,id=disk,format=raw,file={}", disk.display()))
        // Its serial gives it a by-id name, as a real disk's would.
        .args(["-device", "virtio-blk-device,drive=disk,serial=test-disk"])
        .arg("-drive")
        .arg(format!("if=none,id=nvme,format=raw,file={}", nvme.display()))
        .args(["-device", "nvme,drive=nvme,serial=data-disk"])
        // A network card on QEMU's own user-mode network, which needs no
        // setup or privileges here. Its DHCP server gives the node
        // 10.0.2.15/24, a route through 10.0.2.2, DNS at 10.0.2.3 and the
        // hostname node0 in the domain lan.test. Connections to `port`
        // here reach apid on the machine, and to each port `NODE_FORWARD`
        // names, the machine's port it pairs it with.
        .arg("-netdev")
        .arg(format!(
            "user,id=net,hostname=node0,domainname=lan.test,hostfwd=tcp:127.0.0.1:{port}-10.0.2.15:{API_PORT}{}",
            forwards()?
        ))
        .args(["-device", "virtio-net-device,netdev=net"]);
    // A second network card on a segment shared with other machines, as
    // servers on one switch are, where QEMU's user network is each
    // machine's alone and carries no multicast: `<disk>.segment` names it
    // (`segment::write`).
    if let Some(segment) = segment::read(disk)? {
        qemu.arg("-netdev")
            .arg(format!(
                "dgram,id=segment,local.type=unix,local.path={},remote.type=unix,remote.path={}",
                segment.local.display(),
                segment.hub.display()
            ))
            .args([
                "-device",
                // On PCI, which Linux finds after the virtio-mmio card, so
                // QEMU's own network stays eth0, as the node's config has it.
                &format!("virtio-net-pci,netdev=segment,mac={}", segment.mac),
            ]);
    }
    qemu
        // A hardware watchdog, on virt's PCI bus, which restarts the
        // machine if init stops petting it.
        .args(["-device", "i6300esb"])
        // A TPM 2.0, which the firmware measures what it boots into. No
        // physical-presence interface: its memory isn't page aligned,
        // which macOS's hypervisor refuses, and Linux doesn't use it.
        .arg("-chardev")
        .arg(format!("socket,id=tpm,path={}", tpm.display()))
        .args(["-tpmdev", "emulator,id=tpm0,chardev=tpm"])
        .args(["-device", "tpm-tis-device,tpmdev=tpm0,ppi=off"])
        // The monitor, on a Unix socket beside the disk, to change the
        // machine from outside, as a cable or a disk would.
        .arg("-monitor")
        .arg(format!("unix:{},server,nowait", socket.display()))
        .args(["-display", "none", "-serial", "stdio"]);
    Ok(qemu)
}

/// The machine's monitor socket.
pub fn monitor(disk: &Path) -> PathBuf {
    disk.with_extension("monitor")
}

/// Starts the machine's TPM, keeping its state beside the disk, and
/// returns the socket QEMU reaches it on. It ends when QEMU does.
fn tpm(disk: &Path) -> Result<PathBuf, String> {
    let dir = disk.with_extension("tpm");
    fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let socket = dir.join("socket");
    // One left by a killed QEMU's swtpm, which ended with it.
    let _ = fs::remove_file(&socket);
    let status = Command::new("swtpm")
        .args(["socket", "--tpm2", "--daemon", "--terminate"])
        .arg("--tpmstate")
        .arg(format!("dir={}", dir.display()))
        .arg("--ctrl")
        .arg(format!("type=unixio,path={}", socket.display()))
        .status()
        .map_err(|err| format!("starting swtpm: {err}"))?;
    if !status.success() {
        return Err("swtpm didn't start".to_owned());
    }
    Ok(socket)
}

/// How QEMU runs arm64 here: the hypervisor on an arm64 Mac or Linux with
/// KVM, emulation otherwise.
fn accelerator() -> &'static [&'static str] {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        &["-accel", "hvf", "-cpu", "host"]
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64"))
        && Path::new("/dev/kvm").exists()
    {
        &["-accel", "kvm", "-cpu", "host"]
    } else {
        &["-accel", "tcg", "-cpu", "max"]
    }
}

/// Runs `qemu` on this terminal for a person: Ctrl-C goes to the machine,
/// not to QEMU, and Ctrl-A X stops it, QEMU's own way. Once it stops, the
/// terminal is put back as it was: the console program draws full-screen,
/// in the alternate screen, with no cursor, and QEMU only restores its own
/// settings.
pub fn interactive(qemu: &Command) -> Result<(), String> {
    let mut person = Command::new(qemu.get_program());
    let mut args = qemu.get_args().peekable();
    while let Some(arg) = args.next() {
        if arg == "-serial" && args.peek().is_some_and(|next| *next == "stdio") {
            args.next();
            person.args([
                "-chardev",
                "stdio,id=serial,mux=on,signal=off",
                "-serial",
                "chardev:serial",
            ]);
        } else {
            person.arg(arg);
        }
    }
    let ran = person.status();
    // Out of the alternate screen, the cursor back, styles off.
    print!("\x1b[?1049l\x1b[?25h\x1b[0m\r\n");
    let _ = std::io::Write::flush(&mut std::io::stdout());
    match ran {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("qemu ended with {status}")),
        Err(err) => Err(format!("running qemu: {err}")),
    }
}

/// A machine's second link, on a segment shared with other machines, as
/// servers on one switch are: each machine's card a Unix datagram socket
/// of its own, sending to the segment's hub, which whoever boots them runs
/// while they do (`hubs`) and which sends each frame on to every other
/// machine's socket; and a hardware address each, since QEMU gives every
/// card the same one unless told. QEMU's multicast netdevs bind the
/// group's address, which macOS refuses to send from, so the hub stands in
/// for a switch.
pub mod segment {
    use std::{
        fs,
        os::unix::net::UnixDatagram,
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::Duration,
    };

    pub struct Segment {
        pub local: PathBuf,
        pub hub: PathBuf,
        pub mac: String,
    }

    fn path(disk: &Path) -> PathBuf {
        disk.with_extension("segment")
    }

    /// Joins the machines of `disks` on one segment, whose sockets are in
    /// `dir` (a Unix socket's path is short, 104 bytes on macOS): the nth
    /// machine's `<n>.sock`, with a hardware address ending in n, and the
    /// hub's `hub.sock`.
    pub fn write(disks: &[&Path], dir: &Path) -> Result<(), String> {
        fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
        for (n, disk) in disks.iter().enumerate() {
            let text = format!(
                "local={}\nhub={}\nmac=52:54:00:00:01:{:02x}\n",
                dir.join(format!("{}.sock", n + 1)).display(),
                dir.join("hub.sock").display(),
                n + 1
            );
            fs::write(path(disk), text)
                .map_err(|err| format!("{}: {err}", path(disk).display()))?;
        }
        Ok(())
    }

    /// A running hub; it stops when dropped.
    pub struct Hub {
        stop: Arc<AtomicBool>,
        thread: Option<thread::JoinHandle<()>>,
        socket: PathBuf,
    }

    impl Drop for Hub {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            let _ = fs::remove_file(&self.socket);
        }
    }

    /// Runs the hub of every segment `disks` are on: each frame a machine
    /// sends goes on to every other machine of its segment.
    pub fn hubs(disks: &[&Path]) -> Result<Vec<Hub>, String> {
        let mut segments: std::collections::BTreeMap<PathBuf, Vec<PathBuf>> = Default::default();
        for disk in disks {
            if let Some(segment) = read(disk)? {
                segments.entry(segment.hub).or_default().push(segment.local);
            }
        }
        segments
            .into_iter()
            .map(|(hub, members)| run(hub, members))
            .collect()
    }

    fn run(path: PathBuf, members: Vec<PathBuf>) -> Result<Hub, String> {
        let _ = fs::remove_file(&path);
        let socket =
            UnixDatagram::bind(&path).map_err(|err| format!("{}: {err}", path.display()))?;
        socket
            .set_read_timeout(Some(Duration::from_millis(200)))
            .map_err(|err| err.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = thread::spawn(move || {
            let mut frame = vec![0u8; 65536];
            while !stopped.load(Ordering::Relaxed) {
                let Ok((length, from)) = socket.recv_from(&mut frame) else {
                    continue;
                };
                let from = from.as_pathname().map(Path::to_path_buf);
                for member in &members {
                    if Some(member) != from.as_ref() {
                        // A machine not up yet, or gone, misses the frame,
                        // as on a switch.
                        let _ = socket.send_to(&frame[..length], member);
                    }
                }
            }
        });
        Ok(Hub {
            stop,
            thread: Some(thread),
            socket: path,
        })
    }

    /// The segment `<disk>.segment` names, if there is one.
    pub fn read(disk: &Path) -> Result<Option<Segment>, String> {
        let Ok(text) = fs::read_to_string(path(disk)) else {
            return Ok(None);
        };
        let field = |name: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(&format!("{name}=")))
                .map(str::to_owned)
                .ok_or_else(|| format!("{} names no {name}", path(disk).display()))
        };
        let segment = Segment {
            local: field("local")?.into(),
            hub: field("hub")?.into(),
            mac: field("mac")?,
        };
        // A socket a killed QEMU left would refuse the bind.
        let _ = fs::remove_file(&segment.local);
        Ok(Some(segment))
    }
}
