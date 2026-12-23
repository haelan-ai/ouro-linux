// SPDX-License-Identifier: MPL-2.0

//! Collect output before a state service exists. A missing screen must never prevent boot.

use journal::Stream;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::thread;

/// The console program: a full-screen view of the node, its logs and the
/// kernel's messages, on the console itself.
pub(super) const CONSOLE: &str = "/bin/plugins/console";

/// Whether the console is lines, as programs write them, rather than the
/// console program's screen: when the kernel command line says
/// `ouro.node.console=plain`, as tests' images do, or when the image has no
/// console program.
pub(super) fn plain() -> bool {
    static PLAIN: OnceLock<bool> = OnceLock::new();
    *PLAIN.get_or_init(|| {
        let cmdline = std::fs::read_to_string("/proc/cmdline").unwrap_or_default();
        plugin::kernel::argument(&cmdline, "node.console") == Some("plain")
            || !Path::new(CONSOLE).exists()
    })
}

pub(super) fn say(text: &str) {
    if plain() {
        println!("{text}");
    }
    static INIT: OnceLock<Mutex<journal::Writer>> = OnceLock::new();
    let writer = INIT.get_or_init(|| Mutex::new(journal::Writer::new(journal::DIR, "init")));
    record(writer, Stream::Out, text);
}

/// Keeps `text` in a program's log, at the time since boot. Before `/run`
/// is mounted there is nowhere to keep it, and it is on the console only.
fn record(writer: &Mutex<journal::Writer>, stream: Stream, text: &str) {
    let now = syscall::clock::since_boot().unwrap_or_default();
    if let Ok(mut writer) = writer.lock() {
        let _ = writer.write(now, stream, text);
    }
}

/// Keeps the kernel's messages as a journal of their own, `dmesg`, beside
/// the programs', so `Logs` (and `ouro logs`) gives them with the rest,
/// in time order: each `/dev/kmsg` record at its own time since boot, on
/// the error stream when its priority is error or worse, with the facility
/// the kernel gave it, so a reader tells the kernel's own lines from what a
/// program wrote into its log. From boot on, since `/dev/kmsg` starts with
/// what the kernel still holds.
pub(super) fn keep_kernel_messages() {
    thread::spawn(|| {
        let Ok(mut kmsg) = std::fs::File::open("/dev/kmsg") else {
            say!("init: reading /dev/kmsg failed: the kernel's messages aren't kept");
            return;
        };
        let mut writer = journal::Writer::new(journal::DIR, "dmesg");
        let mut buf = vec![0u8; 8192];
        loop {
            // Each read is one record: `<priority>,<sequence>,<time>,<flags>;
            // <text>`, then any continuation lines, each led by a space.
            let len = match kmsg.read(&mut buf) {
                Ok(len) => len,
                // Overwritten before it was read: go on with the next.
                Err(err) if err.raw_os_error() == Some(32) => continue,
                Err(_) => return,
            };
            let record = String::from_utf8_lossy(&buf[..len]);
            let Some((head, text)) = record.split_once(';') else {
                continue;
            };
            let mut fields = head.split(',');
            let read: Option<u32> = fields.next().and_then(|f| f.parse().ok());
            let priority = read.unwrap_or(6);
            let micros: u64 = fields.nth(1).and_then(|f| f.parse().ok()).unwrap_or(0);
            let text = text.lines().next().unwrap_or_default();
            let stream = if priority & 7 <= 3 {
                Stream::Err
            } else {
                Stream::Out
            };
            // The priority's high bits: the kernel's own lines are 0, and
            // the kernel gives none a program writes. A record whose
            // priority can't be read is nobody's.
            let facility = read
                .and_then(|priority| u8::try_from(priority >> 3).ok())
                .unwrap_or(u8::MAX);
            let _ = writer.write_kernel(
                std::time::Duration::from_micros(micros),
                stream,
                facility,
                text,
            );
        }
    });
}

/// Reads each line a program writes to `stream`, puts it on the console as
/// it was, and keeps it in the program's log.
pub(super) fn capture(
    output: impl Read + Send + 'static,
    stream: Stream,
    writer: &'static Mutex<journal::Writer>,
) {
    thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            let Ok(line) = line else { break };
            if plain() {
                println!("{line}");
            }
            record(writer, stream, &line);
        }
    });
}
