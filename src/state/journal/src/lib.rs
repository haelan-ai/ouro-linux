// SPDX-License-Identifier: MPL-2.0

//! Programs' logs as the node keeps them: its journal.
//!
//! init reads every line each program it runs writes, to stdout or stderr,
//! and keeps it as an entry: when, which stream, and the text. Each
//! program's entries go to its own file under [`DIR`], one per line:
//!
//! ```text
//! 1073421 o network: eth0 leased 10.0.2.15/24
//! 1351002 e time: asking time.cloudflare.com failed: …
//! ```
//!
//! the time in microseconds since boot, `o` or `e` for the stream, and the
//! text. The kernel's own log, which init keeps as the journal `dmesg`,
//! keeps beside the stream each record's facility, as the kernel gives it,
//! after a `/`:
//!
//! ```text
//! 12400113 e/0 NVRM: Xid (PCI:000f:01:00): 119, Timeout after 7s …
//! 12500021 o/1 a line a program wrote into the kernel's log
//! ```
//!
//! The kernel's own lines carry facility 0, and a line a program writes
//! into the kernel's log never does: the kernel gives it the user facility,
//! 1, unless it names another, never 0. A file is bounded: past [`LIMIT`] it becomes `<program>.1`,
//! replacing the one before, and a new one starts, so a program's logs take
//! at most twice that. They live in memory, under `/run`, and go with each
//! boot.
//!
//! [`read`] gives a program's entries, oldest first, and [`Follower`]
//! gives the ones written since. Everything here uses `std` alone, so it is
//! tested on the host.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Duration,
};

/// Where programs' logs are kept.
pub const DIR: &str = "/run/node/log";

/// How large one program's log file grows before it's set aside.
pub const LIMIT: u64 = 256 << 10;

/// Which of a program's outputs a line came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Out,
    Err,
}

/// One line a program wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub program: String,
    /// When, since boot.
    pub time: Duration,
    pub stream: Stream,
    /// The kernel's facility, for a record of the kernel's log: [`KERNEL`]
    /// for the kernel's own lines. `None` for a program's own output.
    pub facility: Option<u8>,
    pub text: String,
}

/// The facility of the kernel's own lines in its log, which no program can
/// give a line it writes there.
pub const KERNEL: u8 = 0;

/// Appends a program's entries to its log file.
pub struct Writer {
    dir: PathBuf,
    program: String,
    file: Option<File>,
    size: u64,
}

impl Writer {
    /// A writer for `program`'s log in `dir`, which it makes when it first
    /// writes.
    pub fn new(dir: impl Into<PathBuf>, program: &str) -> Self {
        Self {
            dir: dir.into(),
            program: program.to_owned(),
            file: None,
            size: 0,
        }
    }

    /// Appends one entry: `text`, one line, written to `stream` at
    /// `time` since boot.
    pub fn write(&mut self, time: Duration, stream: Stream, text: &str) -> io::Result<()> {
        self.write_with(time, stream, None, text)
    }

    /// Appends one record of the kernel's log, as [`write`](Self::write),
    /// with the `facility` the kernel gave it.
    pub fn write_kernel(
        &mut self,
        time: Duration,
        stream: Stream,
        facility: u8,
        text: &str,
    ) -> io::Result<()> {
        self.write_with(time, stream, Some(facility), text)
    }

    fn write_with(
        &mut self,
        time: Duration,
        stream: Stream,
        facility: Option<u8>,
        text: &str,
    ) -> io::Result<()> {
        if self.file.is_none() || self.size >= LIMIT {
            self.open()?;
        }
        let line = format!(
            "{} {}{} {}\n",
            time.as_micros(),
            match stream {
                Stream::Out => 'o',
                Stream::Err => 'e',
            },
            facility.map_or_else(String::new, |facility| format!("/{facility}")),
            text.trim_end_matches(['\r', '\n'])
        );
        let file = self.file.as_mut().expect("opened above");
        file.write_all(line.as_bytes())?;
        self.size += line.len() as u64;
        Ok(())
    }

    /// Opens the program's log, setting a full one aside first.
    fn open(&mut self) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(&self.program);
        let size = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        if size >= LIMIT {
            fs::rename(&path, self.dir.join(format!("{}.1", self.program)))?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        self.size = file.metadata()?.len();
        self.file = Some(file);
        Ok(())
    }
}

/// The programs that have logs in `dir`.
pub fn programs(dir: &Path) -> Vec<String> {
    let mut programs: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.ends_with(".1") && !name.starts_with('.'))
        .collect();
    programs.sort();
    programs
}

/// `program`'s entries in `dir`, oldest first: the set-aside file's, then
/// the current one's.
pub fn read(dir: &Path, program: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    for name in [format!("{program}.1"), program.to_owned()] {
        if let Ok(text) = fs::read_to_string(dir.join(name)) {
            entries.extend(text.lines().filter_map(|line| parse(program, line)));
        }
    }
    entries
}

/// The entry a log file's `line` holds.
pub fn parse(program: &str, line: &str) -> Option<Entry> {
    let (micros, rest) = line.split_once(' ')?;
    let (stream, text) = rest.split_once(' ').unwrap_or((rest, ""));
    let (stream, facility) = match stream.split_once('/') {
        Some((stream, facility)) => (stream, Some(facility.parse().ok()?)),
        None => (stream, None),
    };
    Some(Entry {
        program: program.to_owned(),
        time: Duration::from_micros(micros.parse().ok()?),
        stream: match stream {
            "o" => Stream::Out,
            "e" => Stream::Err,
            _ => return None,
        },
        facility,
        text: text.to_owned(),
    })
}

/// The entries written to one program's log since it was last asked.
pub struct Follower {
    path: PathBuf,
    program: String,
    /// How far into the current file it has read, and which file that is,
    /// so it notices when the file is set aside and a new one started.
    read: u64,
    file: Option<(u64, u64)>,
    partial: String,
}

impl Follower {
    /// Follows `program`'s log in `dir` from its end as it is now.
    pub fn new(dir: &Path, program: &str) -> Self {
        let path = dir.join(program);
        let read = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        Self {
            file: identity(&path),
            path,
            program: program.to_owned(),
            read,
            partial: String::new(),
        }
    }

    /// Reads the log from its start instead, as for a program that began
    /// logging after the follower was made.
    pub fn rewind(&mut self) {
        self.read = 0;
        self.file = identity(&self.path);
    }

    /// The entries written since the last call. A file set aside since
    /// then is read to its end first.
    pub fn written(&mut self) -> Vec<Entry> {
        let mut text = String::new();
        let now = identity(&self.path);
        if now != self.file {
            // The file was set aside: finish it, then start the new one.
            let aside = self.path.with_file_name(format!("{}.1", self.program));
            if identity(&aside) == self.file {
                text.push_str(&tail(&aside, self.read));
            }
            self.file = now;
            self.read = 0;
        }
        let new = tail(&self.path, self.read);
        self.read += new.len() as u64;
        text.push_str(&new);

        // A line still being written waits for its end.
        self.partial.push_str(&text);
        let complete = self.partial.rfind('\n').map_or(0, |end| end + 1);
        let lines: String = self.partial.drain(..complete).collect();
        lines
            .lines()
            .filter_map(|line| parse(&self.program, line))
            .collect()
    }
}

/// Which file is at `path`, if any: its device and inode.
fn identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).ok().map(|meta| (meta.dev(), meta.ino()))
}

/// The text of the file at `path` from `offset` on.
fn tail(path: &Path, offset: u64) -> String {
    let mut text = String::new();
    if let Ok(mut file) = File::open(path)
        && file.seek(SeekFrom::Start(offset)).is_ok()
    {
        let _ = file.read_to_string(&mut text);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("log-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn records_are_written_read_and_followed() {
        let dir = dir("follow");
        let mut writer = Writer::new(&dir, "network");
        writer
            .write(Duration::from_micros(5), Stream::Out, "eth0 up\n")
            .unwrap();
        let mut follower = Follower::new(&dir, "network");
        writer
            .write(Duration::from_micros(7), Stream::Err, "lease refused")
            .unwrap();

        assert_eq!(read(&dir, "network").len(), 2);
        assert_eq!(
            follower.written(),
            [Entry {
                program: "network".into(),
                time: Duration::from_micros(7),
                stream: Stream::Err,
                facility: None,
                text: "lease refused".into(),
            }]
        );
        assert!(follower.written().is_empty());
        assert_eq!(programs(&dir), ["network"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_kernels_records_keep_their_facility() {
        let dir = dir("facility");
        let mut writer = Writer::new(&dir, "dmesg");
        writer
            .write_kernel(
                Duration::from_micros(9),
                Stream::Err,
                KERNEL,
                "NVRM: a fault",
            )
            .unwrap();
        writer
            .write_kernel(Duration::from_micros(11), Stream::Out, 1, "NVRM: a fault")
            .unwrap();
        let read = read(&dir, "dmesg");
        let facilities: Vec<Option<u8>> = read.iter().map(|entry| entry.facility).collect();
        assert_eq!(facilities, [Some(KERNEL), Some(1)]);
        assert_eq!(read[0].text, "NVRM: a fault");
        // A program's line has none.
        assert_eq!(parse("network", "5 o eth0 up").unwrap().facility, None);
        // A facility that isn't a number isn't a line.
        assert_eq!(parse("dmesg", "5 o/k eth0 up"), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_full_log_is_set_aside_and_followed_across() {
        let dir = dir("rotate");
        let mut writer = Writer::new(&dir, "time");
        let line = "x".repeat(1000);
        writer.write(Duration::ZERO, Stream::Out, &line).unwrap();
        let mut follower = Follower::new(&dir, "time");
        // Follow as a reader does, a few entries at a time, while the log
        // fills and is set aside.
        let (mut written, mut followed) = (0, 0);
        while !dir.join("time.1").exists() || written % 10 != 0 {
            writer
                .write(Duration::from_micros(written), Stream::Out, &line)
                .unwrap();
            written += 1;
            if written % 10 == 0 {
                followed += follower.written().len() as u64;
            }
        }
        // Every entry is read, across both files, and every one written
        // after the follower began was followed.
        assert_eq!(read(&dir, "time").len() as u64, written + 1);
        assert_eq!(followed, written);
        fs::remove_dir_all(dir).unwrap();
    }
}
