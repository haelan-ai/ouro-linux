// SPDX-License-Identifier: MPL-2.0

//! The kernel's last words from a boot that crashed, as pstore keeps them
//! (on our boards in UEFI variables, efi-pstore): the end of the kernel's
//! log at an oops or a panic, which the next boot finds as files in
//! [`DIR`], init's mount. A dump is cut into parts, a file each, each
//! starting with a line `<Reason>#<count> Part<n>`; Part1 holds the log's
//! end, the higher parts what came before it. A compressed dump is read
//! back decompressed, by the kernel.
//!
//! What a dump says is evidence, not proof: a kernel that was compromised
//! can write anything there. Its SHA-256 says which bytes were read.

#[cfg(test)]
mod tests;

use std::{
    path::Path,
    time::{Duration, SystemTime},
};

/// Where init mounts pstore.
pub const DIR: &str = "/sys/fs/pstore";

/// How far apart a dump's parts may be written and still be one dump: the
/// kernel stamps each part as it writes it.
const APART: Duration = Duration::from_secs(10);

/// One file pstore shows.
#[derive(Clone, Debug)]
pub struct Part {
    /// Its name in [`DIR`].
    pub file: String,
    /// When the kernel wrote it.
    pub time: SystemTime,
    /// What it holds.
    pub bytes: Vec<u8>,
}

/// One dump, its parts put back together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crash {
    /// When the kernel wrote it: its newest part's time.
    pub when: SystemTime,
    /// Why, as the kernel says it, lowercase: `oops`, `panic`, or another,
    /// such as `emergency`; `unknown` for a part with no header.
    pub reason: String,
    /// The kernel that died, as its log names it (`7.3.8-ouro-linux`), and
    /// its build (`#1 SMP PREEMPT …`'s number), when the log says.
    pub release: Option<String>,
    pub build: Option<String>,
    /// The log's end, oldest line first, without the parts' headers.
    pub text: String,
    /// The SHA-256 of the raw dump: its files' bytes, headers and all, in
    /// the text's order.
    pub sha256: String,
    /// Its files in [`DIR`], to erase once it is kept.
    pub files: Vec<String>,
}

/// The dumps in `dir`: each `dmesg-` file, the kernel's log. Other kinds
/// (a console's, a program's messages) are left as they are.
pub fn read(dir: &Path) -> std::io::Result<Vec<Crash>> {
    let mut parts = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let file = entry.file_name().to_string_lossy().into_owned();
        if !file.starts_with("dmesg-") {
            continue;
        }
        let time = entry.metadata()?.modified()?;
        parts.push(Part {
            file,
            time,
            bytes: std::fs::read(entry.path())?,
        });
    }
    Ok(crashes(parts))
}

/// A dump as its parts are gathered: its reason and count, when its first
/// part was written, and its parts, each with its number.
type Dump = (Option<(String, u32)>, SystemTime, Vec<(u32, Part)>);

/// `parts` as the dumps they make: parts of one reason and count written
/// close together are one dump.
pub fn crashes(mut parts: Vec<Part>) -> Vec<Crash> {
    parts.sort_by_key(|part| part.time);
    let mut dumps: Vec<Dump> = Vec::new();
    for part in parts {
        let header = header(&part.bytes);
        let key = header
            .as_ref()
            .map(|(reason, count, _)| (reason.clone(), *count));
        let number = header.as_ref().map_or(1, |(_, _, number)| *number);
        let joins = dumps.iter_mut().rev().find(|(have, first, _)| {
            key.is_some()
                && *have == key
                && part.time.duration_since(*first).unwrap_or_default() <= APART
        });
        match joins {
            Some((_, _, parts)) => parts.push((number, part)),
            None => dumps.push((key, part.time, vec![(number, part)])),
        }
    }
    dumps
        .into_iter()
        .map(|(key, _, mut parts)| {
            // The oldest of the log first: the highest part.
            parts.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.file.cmp(&b.1.file)));
            let mut raw = Vec::new();
            let mut text = String::new();
            for (_, part) in &parts {
                raw.extend_from_slice(&part.bytes);
                let body = String::from_utf8_lossy(&part.bytes);
                let body = match header(&part.bytes) {
                    Some(_) => body
                        .split_once('\n')
                        .map_or("", |(_, rest)| rest)
                        .to_owned(),
                    None => body.into_owned(),
                };
                text.push_str(&body);
                if !text.ends_with('\n') && !text.is_empty() {
                    text.push('\n');
                }
            }
            let (release, build) = kernel(&text);
            Crash {
                when: parts
                    .iter()
                    .map(|(_, part)| part.time)
                    .max()
                    .unwrap_or(SystemTime::UNIX_EPOCH),
                reason: key
                    .map_or_else(|| "unknown".to_owned(), |(reason, _)| reason.to_lowercase()),
                release,
                build,
                sha256: protocol::history::Hash::of(&raw).to_string(),
                files: parts.iter().map(|(_, part)| part.file.clone()).collect(),
                text,
            }
        })
        .collect()
}

/// A dump's line as the kernel wrote it, `<priority>[ time] text`: its
/// text, if it is the kernel's own, its priority's facility the kernel's
/// (0), which no program can give a line it writes into the kernel's log.
pub fn kernels(line: &str) -> Option<&str> {
    let (priority, rest) = line.strip_prefix('<')?.split_once('>')?;
    let priority: u32 = priority.parse().ok()?;
    if priority >> 3 != 0 {
        return None;
    }
    let rest = match rest.strip_prefix('[') {
        Some(time) => time.split_once(']')?.1,
        None => rest,
    };
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

/// A part's header, `<Reason>#<count> Part<n>`: the reason, the count and
/// the part's number.
fn header(bytes: &[u8]) -> Option<(String, u32, u32)> {
    let line = bytes.split(|&b| b == b'\n').next()?;
    let line = std::str::from_utf8(line).ok()?.trim();
    let (reason, rest) = line.split_once('#')?;
    let (count, part) = rest.split_once(" Part")?;
    if reason.is_empty() || !reason.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    Some((reason.to_owned(), count.parse().ok()?, part.parse().ok()?))
}

/// The kernel that died, as its log says on the line naming the CPU and
/// the task (`CPU: 3 UID: 0 PID: 1 Comm: init Not tainted 7.3.8-ouro-linux
/// #1 …`): its release and its build.
fn kernel(text: &str) -> (Option<String>, Option<String>) {
    for line in text.lines().filter(|line| line.contains(" Comm: ")) {
        let Some((_, after)) = line.split_once("ainted") else {
            continue;
        };
        let mut words = after.split_whitespace();
        if let Some(release) = words
            .by_ref()
            .find(|word| word.starts_with(|c: char| c.is_ascii_digit()) && word.contains('.'))
        {
            let build = words.next().filter(|word| word.starts_with('#'));
            return (Some(release.to_owned()), build.map(str::to_owned));
        }
    }
    (None, None)
}
