// SPDX-License-Identifier: MPL-2.0

//! A declaration's probe entries ([`crate::reading`]) as the jobs the
//! loader hands the probes: each entry a slot of its kind, in the entries'
//! order, its fields found by name in each tracepoint's tracefs `format`
//! file, its `when` values turned from the kernel's names into numbers, and
//! written as the bytes a generic probe reads from its `CONFIG` slot. Apart
//! from the kernel, so it is tested on the host; the loader writes the
//! bytes, freezes the map and attaches each job's program.

use crate::reading::{Kind, Reading, duration};

/// How many slots of each kind the probes are built with: the compiled
/// object's capacity, which the loader checks the object holds.
pub const COUNTS: u32 = 48;
pub const LASTS: u32 = 16;
pub const SPANS: u32 = 16;

/// Where each kind's slots start in `CONFIG`: counts, lasts, span starts,
/// then span ends.
pub const LAST_BASE: u32 = COUNTS;
pub const SPAN_BASE: u32 = COUNTS + LASTS;
pub const END_BASE: u32 = COUNTS + LASTS + SPANS;
/// `CONFIG`'s length, in slots.
pub const SLOTS: u32 = COUNTS + LASTS + 2 * SPANS;

/// The bytes of one slot's job.
pub const CONFIG_SIZE: usize = 112;

/// What a reading is kept by, as a probe reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    None = 0,
    /// The current task's cgroup id.
    Program = 1,
    /// A number, of the field's size.
    Number = 2,
    /// A `__data_loc` string.
    Located = 3,
    /// A fixed array of characters, such as `comm`.
    Array = 4,
}

/// A field of a tracepoint's record, as its `format` file says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    pub offset: u32,
    pub size: u32,
    /// A `__data_loc` field: its value is where its data is.
    pub located: bool,
    /// An array, such as `char comm[16]`.
    pub array: bool,
}

/// The field `name` of the tracepoint whose `format` file is `format`.
pub fn field(format: &str, name: &str) -> Option<Field> {
    format.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("field:")?;
        let mut parts = rest.split(';');
        let declaration = parts.next()?.trim();
        let declared = declaration.rsplit(' ').next()?;
        if declared.split('[').next()? != name {
            return None;
        }
        let value = |key: &str| -> Option<u32> {
            rest.split(';')
                .find_map(|part| part.trim().strip_prefix(key))?
                .trim()
                .parse()
                .ok()
        };
        Some(Field {
            offset: value("offset:")?,
            size: value("size:")?,
            located: declaration.starts_with("__data_loc"),
            array: declared.contains('['),
        })
    })
}

/// The number a tracepoint prints by `name` for `field`, from its format's
/// `__print_symbolic(REC->field, { n, "NAME" }, ...)`.
fn symbol(format: &str, field: &str, name: &str) -> Option<i64> {
    let start = format.find(&format!("__print_symbolic(REC->{field},"))?;
    let mut rest = &format[start..];
    while let Some(open) = rest.find('{') {
        let close = rest[open..].find('}')?;
        let pair = &rest[open + 1..open + close];
        if let Some((number, said)) = pair.split_once(',')
            && said.trim().trim_matches('"') == name
        {
            return number.trim().parse().ok();
        }
        rest = &rest[open + close..];
    }
    None
}

/// The kernel's names for numbers it prints none of in a format: errors, as
/// a system call returns them (negative), and signals. One place.
const NAMES: [(&str, i64); 16] = [
    ("EPERM", -1),
    ("ENOENT", -2),
    ("EINTR", -4),
    ("EIO", -5),
    ("ENOMEM", -12),
    ("EACCES", -13),
    ("EBUSY", -16),
    ("EINVAL", -22),
    ("ENOSPC", -28),
    ("ETIMEDOUT", -110),
    ("SIGILL", 4),
    ("SIGABRT", 6),
    ("SIGBUS", 7),
    ("SIGFPE", 8),
    ("SIGKILL", 9),
    ("SIGSEGV", 11),
];

/// `value` of `field` as a number: the format's own name for it first,
/// then the kernel's names this library keeps, then a number.
pub fn number(format: &str, field: &str, value: &str) -> Option<i64> {
    symbol(format, field, value)
        .or_else(|| {
            NAMES
                .iter()
                .find(|(name, _)| *name == value)
                .map(|(_, n)| *n)
        })
        .or_else(|| value.parse().ok())
}

/// One job: the slot it fills, the program that runs it, the tracepoint it
/// attaches to, and its `CONFIG` bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    /// The entry's place in the declaration's `reading` list.
    pub place: usize,
    pub slot: u32,
    pub program: String,
    pub event: String,
    pub config: [u8; CONFIG_SIZE],
}

/// Every entry's jobs, given each tracepoint's `format` file text by
/// `formats`, or what's wrong, naming the entry by its place.
pub fn jobs(
    readings: &[Reading],
    formats: &dyn Fn(&str) -> Option<String>,
) -> Result<Vec<Job>, String> {
    let (mut counts, mut lasts, mut spans) = (0u32, 0u32, 0u32);
    let mut out = Vec::new();
    for (place, entry) in readings.iter().enumerate() {
        let refused = |why: String| format!("reading {place} ({}): {why}", entry.events.join(", "));
        let (slot, program) = match entry.kind {
            Kind::Count => (counts, "count"),
            Kind::Last => (lasts, "last"),
            Kind::Span => (spans, "span_start"),
        };
        let (capacity, base) = match entry.kind {
            Kind::Count => (COUNTS, 0),
            Kind::Last => (LASTS, LAST_BASE),
            Kind::Span => (SPANS, SPAN_BASE),
        };
        if slot >= capacity {
            return Err(refused(format!(
                "the probes hold {capacity} {} readings, and this is one more",
                program.trim_end_matches("_start")
            )));
        }
        for event in &entry.events {
            let format = formats(event).ok_or_else(|| refused(format!("{event} has no format")))?;
            let config = config(entry, &format, &entry.on).map_err(refused)?;
            out.push(Job {
                place,
                slot: base + slot,
                program: format!("{program}{slot}"),
                event: event.clone(),
                config,
            });
        }
        if let (Kind::Span, Some(until)) = (entry.kind, &entry.until) {
            let format = formats(until).ok_or_else(|| refused(format!("{until} has no format")))?;
            let mut end = entry.clone();
            end.when = None;
            end.add = None;
            end.by = None;
            let config = config(&end, &format, &entry.on).map_err(refused)?;
            out.push(Job {
                place,
                slot: END_BASE + slot,
                program: format!("span_end{slot}"),
                event: until.clone(),
                config,
            });
        }
        match entry.kind {
            Kind::Count => counts += 1,
            Kind::Last => lasts += 1,
            Kind::Span => spans += 1,
        }
    }
    Ok(out)
}

/// The `CONFIG` bytes of `entry` on the tracepoint whose format is
/// `format`, its span matched on `on`.
fn config(entry: &Reading, format: &str, on: &[String]) -> Result<[u8; CONFIG_SIZE], String> {
    let mut bytes = [0u8; CONFIG_SIZE];
    let mut put = |at: usize, value: &[u8]| bytes[at..at + value.len()].copy_from_slice(value);
    let found =
        |name: &str| field(format, name).ok_or_else(|| format!("its event has no field {name}"));
    // What it's kept by.
    let (key, key_field) = match entry.by.as_deref() {
        None => (Key::None, None),
        Some("program") => (Key::Program, None),
        Some(name) => {
            let field = found(name)?;
            let key = if field.located {
                Key::Located
            } else if field.array {
                Key::Array
            } else if matches!(field.size, 1 | 2 | 4 | 8) {
                Key::Number
            } else {
                return Err(format!("{name} isn't a field a reading can be kept by"));
            };
            (key, Some(field))
        }
    };
    put(0, &(key as u32).to_le_bytes());
    if let Some(field) = key_field {
        put(4, &field.offset.to_le_bytes());
        put(8, &field.size.min(16).to_le_bytes());
    }
    // What a count adds, or a last keeps.
    let value = match entry.kind {
        Kind::Count => entry.add.as_deref(),
        Kind::Last => Some(entry.add.as_deref().unwrap_or(entry.field.as_str())),
        Kind::Span => None,
    };
    if let Some(name) = value {
        let field = found(name)?;
        if !matches!(field.size, 1 | 2 | 4 | 8) || field.located || field.array {
            return Err(format!("{name} isn't a number"));
        }
        put(12, &field.offset.to_le_bytes());
        put(16, &field.size.to_le_bytes());
    }
    // Its filter.
    if let Some((name, values)) = &entry.when {
        let field = found(name)?;
        if !matches!(field.size, 1 | 2 | 4 | 8) || field.located || field.array {
            return Err(format!("when {name} isn't a number"));
        }
        put(20, &field.offset.to_le_bytes());
        put(24, &field.size.to_le_bytes());
        put(28, &(values.len() as u32).to_le_bytes());
        for (at, value) in values.iter().enumerate() {
            let n = number(format, name, value).ok_or_else(|| {
                format!("when {name}: {value} isn't a name the kernel has, or a number")
            })?;
            put(32 + 8 * at, &n.to_le_bytes());
        }
    }
    // Whether it says its events on the ring.
    put(
        64,
        &u32::from(entry.keep.is_some() || entry.quiet.is_some()).to_le_bytes(),
    );
    // A span's match.
    if !on.is_empty() {
        if on.len() > 2 {
            return Err("a span matches on at most two fields".to_owned());
        }
        put(68, &(on.len() as u32).to_le_bytes());
        for (at, name) in on.iter().enumerate() {
            let field = found(name)?;
            put(72 + 4 * at, &field.offset.to_le_bytes());
            put(80 + 4 * at, &field.size.min(8).to_le_bytes());
        }
    }
    // A span's limit, counted in the probe, in nanoseconds.
    if let (Kind::Span, Some(limit)) = (entry.kind, &entry.limit)
        && let crate::reading::Bound::Over(over) = &limit.bound
    {
        let ms = duration(over).unwrap_or(0);
        put(88, &(ms * 1_000_000).to_le_bytes());
    }
    // The quiet spell, in nanoseconds.
    if let Some(quiet) = &entry.quiet {
        put(
            96,
            &(duration(quiet).unwrap_or(0) * 1_000_000).to_le_bytes(),
        );
    }
    Ok(bytes)
}
