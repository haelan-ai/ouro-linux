// SPDX-License-Identifier: MPL-2.0

//! A driver's faults, as its set's file says them (`fault`): what a fault
//! line in the kernel's log looks like, and what each code it prints is
//! called. The kernel plugin matches the kernel's own lines against them;
//! nothing in code names a driver, a vendor or a code.
//!
//! ```text
//! fault:
//!   - driver: nvidia
//!     line: "NVRM: Xid ({device}): {code}, {text}"
//!     keep: 64
//!     codes:
//!       "79": "ROBUST_CHANNEL_GPU_HAS_FALLEN_OFF_THE_BUS"
//!       "119": "GSP_RPC_TIMEOUT"
//! ```
//!
//! - `driver`: the driver whose lines these are, as each record names it:
//!   a word of an ID ([`part`]).
//! - `line`: the line, from its start: literal text, and captures in
//!   braces, `{device}`, `{code}` and `{text}`, each at most once and
//!   `{code}` always. A capture runs to the next literal, the last one to
//!   the line's end; two captures never touch. Nothing else is a pattern:
//!   no wildcards, no classes.
//! - `keep`: how many fault records the driver keeps at most; when one
//!   more appears, the one seen longest ago goes. Where two entries name
//!   one driver, the smaller holds.
//! - `codes`: what each code is called, a code to its name, from the
//!   vendor's own published list. A code it doesn't list is still a fault,
//!   with no name.

/// One entry of a set's `fault`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub driver: String,
    pub line: Line,
    pub keep: usize,
    pub codes: Vec<Code>,
}

/// A code, and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    pub code: String,
    pub name: String,
}

/// A fault line: literals and captures, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    parts: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Literal(String),
    Capture(Capture),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Capture {
    Device,
    Code,
    Text,
}

/// What a line that fits gives: the device, if the line names one, the
/// code, and the text, its own words where it captures them, else the
/// whole line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Matched {
    pub device: Option<String>,
    pub code: String,
    pub text: String,
}

impl Line {
    /// Reads a fault line as the set's file writes it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut parts = Vec::new();
        let mut rest = text;
        while !rest.is_empty() {
            match rest.find('{') {
                Some(0) => {
                    let end = rest
                        .find('}')
                        .ok_or_else(|| format!("{text}: a capture ends with }}"))?;
                    let capture = match &rest[1..end] {
                        "device" => Capture::Device,
                        "code" => Capture::Code,
                        "text" => Capture::Text,
                        other => {
                            return Err(format!(
                                "{text}: {{{other}}} isn't a capture: device, code and text are"
                            ));
                        }
                    };
                    if parts.contains(&Part::Capture(capture)) {
                        return Err(format!("{text}: a capture is there at most once"));
                    }
                    if matches!(parts.last(), Some(Part::Capture(_))) {
                        return Err(format!(
                            "{text}: two captures touch, so neither knows where it ends"
                        ));
                    }
                    parts.push(Part::Capture(capture));
                    rest = &rest[end + 1..];
                }
                found => {
                    let end = found.unwrap_or(rest.len());
                    if rest[..end].contains('}') {
                        return Err(format!("{text}: a }} with no {{"));
                    }
                    parts.push(Part::Literal(rest[..end].to_owned()));
                    rest = &rest[end..];
                }
            }
        }
        if !parts.contains(&Part::Capture(Capture::Code)) {
            return Err(format!("{text}: a fault line captures its {{code}}"));
        }
        Ok(Self { parts })
    }

    /// What `line` gives, if it fits, from its start.
    pub fn matches(&self, line: &str) -> Option<Matched> {
        let mut rest = line;
        let (mut device, mut code, mut text) = (None, None, None);
        let mut parts = self.parts.iter().peekable();
        while let Some(part) = parts.next() {
            match part {
                Part::Literal(literal) => rest = rest.strip_prefix(literal.as_str())?,
                Part::Capture(capture) => {
                    let end = match parts.peek() {
                        Some(Part::Literal(next)) => rest.find(next.as_str())?,
                        _ => rest.len(),
                    };
                    let value = rest[..end].trim();
                    if value.is_empty() {
                        return None;
                    }
                    match capture {
                        Capture::Device => device = Some(value.to_owned()),
                        Capture::Code => code = Some(value.to_owned()),
                        Capture::Text => text = Some(value.to_owned()),
                    }
                    rest = &rest[end..];
                }
            }
        }
        Some(Matched {
            device,
            code: code?,
            text: text.unwrap_or_else(|| line.trim().to_owned()),
        })
    }
}

impl Fault {
    /// What `code` is called, if the list names it.
    pub fn code(&self, code: &str) -> Option<&Code> {
        self.codes.iter().find(|named| named.code == code)
    }
}

/// The first of `faults` whose line `text` fits: its place, and what it
/// gave.
pub fn fits(faults: &[Fault], text: &str) -> Option<(usize, Matched)> {
    faults
        .iter()
        .enumerate()
        .find_map(|(at, fault)| Some((at, fault.line.matches(text)?)))
}

/// The most characters one part of an ID keeps: a `{code}` runs to the
/// next literal, and a line is the driver's to write.
pub const PART: usize = 64;

/// One part of a record's ID, as what a line captured gives it: letters,
/// digits, `.`, `-`, `_` and `:` as they are, anything else `_`, so no part
/// holds the `@` that starts a crash's ID, nor the `/` or `#` of an
/// address; at most [`PART`] characters.
pub fn part(text: &str) -> String {
    text.chars()
        .take(PART)
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '_' | ':' => c,
            _ => '_',
        })
        .collect()
}

/// A fault's record's ID: its driver, device and code, each a [`part`],
/// joined by dots; for a fault read from the dump of a boot that crashed,
/// then `@` and that crash's record's ID, so it is a record of its own and
/// never reads as one of this boot.
pub fn id(driver: &str, device: Option<&str>, code: &str, crash: Option<&str>) -> String {
    let id = [Some(driver), device, Some(code)]
        .into_iter()
        .flatten()
        .map(part)
        .collect::<Vec<_>>()
        .join(".");
    match crash {
        Some(crash) => format!("{id}@{crash}"),
        None => id,
    }
}

/// The crash whose dump a fault's record `id` came from, if one did: what
/// follows its `@`, which no part holds.
pub fn crash_of(id: &str) -> Option<&str> {
    id.split_once('@').map(|(_, crash)| crash)
}

/// A fault as many lines hold it: its record's ID, its entry's place in
/// `faults`, what the latest of its lines gave, and how many there were.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tally {
    pub id: String,
    pub entry: usize,
    pub matched: Matched,
    pub count: u64,
}

/// What `lines`, the kernel's own, oldest first, hold of `faults`, by
/// record ID; `crash`, the crash whose dump they are, if they are one.
pub fn tally<'a>(
    faults: &[Fault],
    lines: impl IntoIterator<Item = &'a str>,
    crash: Option<&str>,
) -> Vec<Tally> {
    let mut found: Vec<Tally> = Vec::new();
    for line in lines {
        let Some((entry, matched)) = fits(faults, line) else {
            continue;
        };
        let id = id(
            &faults[entry].driver,
            matched.device.as_deref(),
            &matched.code,
            crash,
        );
        match found.iter_mut().find(|tally| tally.id == id) {
            Some(tally) => {
                tally.matched = matched;
                tally.count += 1;
            }
            None => found.push(Tally {
                id,
                entry,
                matched,
                count: 1,
            }),
        }
    }
    found
}

/// A fault record as the store holds it, for [`reconcile`]: its ID, its
/// count and when it was seen last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    pub id: String,
    pub count: u64,
    pub at: u64,
}

/// What [`reconcile`] says to do with one record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Take it out: a live fault of a boot before, or a dump's whose crash
    /// is gone.
    Remove(String),
    /// Write this boot's fault: new, or a stored one this boot's journal
    /// says more of, `count` and `at` as they are to be.
    Write { found: Tally, count: u64, at: u64 },
}

/// What a writer starting does with the records it finds, `stored`, given
/// this boot's faults from the kernel's journal as it stands, each with
/// when it was seen last (`this_boot`), and the crashes whose records are
/// there (`crashes`). Whether a live record is a boot before's rests on
/// `first_start`, whether this is the writer's first start this boot, as
/// init counts its starts, never on the clock, which a board without a
/// battery has wrong until it is set: on a first start, every live record
/// there was put back from a boot before. A record that already says what
/// the journal says is left as it is.
pub fn reconcile(
    first_start: bool,
    stored: &[Stored],
    this_boot: &[(Tally, u64)],
    crashes: &[String],
) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut live = Vec::new();
    for record in stored {
        match crash_of(&record.id) {
            Some(crash) if !crashes.iter().any(|kept| kept == crash) => {
                steps.push(Step::Remove(record.id.clone()));
            }
            Some(_) => {}
            None if first_start => steps.push(Step::Remove(record.id.clone())),
            None => live.push(record),
        }
    }
    for (found, at) in this_boot {
        match live.iter().find(|record| record.id == found.id) {
            Some(record) => {
                let (count, at) = (record.count.max(found.count), record.at.max(*at));
                if (count, at) != (record.count, record.at) {
                    steps.push(Step::Write {
                        found: found.clone(),
                        count,
                        at,
                    });
                }
            }
            None => steps.push(Step::Write {
                found: found.clone(),
                count: found.count,
                at: *at,
            }),
        }
    }
    steps
}

/// Reads a set's `fault`, as its file's YAML gives it.
pub fn parse(value: &yaml::Value) -> Result<Vec<Fault>, String> {
    use yaml::Value;
    let Value::List(entries) = value else {
        return Err("fault: a list of entries, each a driver, a line and how many it keeps".into());
    };
    let mut faults = Vec::new();
    for entry in entries {
        let Value::Map(fields) = entry else {
            return Err("fault: each entry is a driver, a line and how many it keeps".into());
        };
        if let Some((other, _)) = fields
            .iter()
            .find(|(name, _)| !["driver", "line", "keep", "codes"].contains(&name.as_str()))
        {
            return Err(format!("fault: {other} isn't a key an entry has"));
        }
        let text = |name: &str| {
            entry
                .get(name)
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .ok_or_else(|| format!("fault: an entry has its {name}, as text"))
        };
        let driver = text("driver")?;
        if part(driver) != driver {
            return Err(format!(
                "fault: {driver}: a driver is one word of an ID, as its records name it: letters, digits, '.', '-', '_' and ':'"
            ));
        }
        let line = Line::parse(text("line")?).map_err(|why| format!("fault: {why}"))?;
        let keep = text("keep")?
            .parse()
            .ok()
            .filter(|keep| *keep > 0)
            .ok_or_else(|| format!("fault: {driver}: keep is how many records, one or more"))?;
        let mut codes = Vec::new();
        match entry.get("codes") {
            None => {}
            Some(Value::Map(table)) => {
                for (code, named) in table {
                    let name = named.as_str().unwrap_or_default();
                    if code.is_empty()
                        || name.is_empty()
                        || codes.iter().any(|c: &Code| c.code == *code)
                    {
                        return Err(format!(
                            "fault: {driver}: each code is named once, by a name"
                        ));
                    }
                    codes.push(Code {
                        code: code.clone(),
                        name: name.to_owned(),
                    });
                }
            }
            Some(_) => {
                return Err(format!(
                    "fault: {driver}: codes is a table, a code to its name"
                ));
            }
        }
        faults.push(Fault {
            driver: driver.to_owned(),
            line,
            keep,
            codes,
        });
    }
    Ok(faults)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As a public forum post quotes a DGX Spark's driver.
    const SPARK: &str = "NVRM: Xid (PCI:000f:01:00): 119, Timeout after 7s of waiting for RPC response from GPU0 GSP!";

    #[test]
    fn the_sparks_line_gives_its_device_code_and_text() {
        let line = Line::parse("NVRM: Xid ({device}): {code}, {text}").unwrap();
        assert_eq!(
            line.matches(SPARK),
            Some(Matched {
                device: Some("PCI:000f:01:00".to_owned()),
                code: "119".to_owned(),
                text: "Timeout after 7s of waiting for RPC response from GPU0 GSP!".to_owned(),
            })
        );
        // From the line's start, and only a line that fits.
        assert_eq!(line.matches(&format!("x {SPARK}")), None);
        assert_eq!(line.matches("NVRM: Xid (PCI:000f:01:00): 119"), None);
        assert_eq!(
            line.matches("NVRM: GPU at PCI:000f:01:00 has fallen off the bus."),
            None
        );
    }

    #[test]
    fn a_line_without_text_or_device_gives_the_whole_line() {
        let line = Line::parse("sysrq: Show {code}").unwrap();
        assert_eq!(
            line.matches("sysrq: Show Memory"),
            Some(Matched {
                device: None,
                code: "Memory".to_owned(),
                text: "sysrq: Show Memory".to_owned(),
            })
        );
        assert_eq!(line.matches("sysrq: Show "), None);
    }

    #[test]
    fn a_line_that_isnt_one_is_refused() {
        for text in [
            "NVRM: Xid ({device}): {text}",
            "NVRM: {code}{text}",
            "NVRM: {code} {code}",
            "NVRM: {code} {name}",
            "NVRM: {code",
            "NVRM: code} {code}",
            "",
        ] {
            assert!(Line::parse(text).is_err(), "{text:?} was taken");
        }
    }

    #[test]
    fn an_entry_reads_with_its_codes() {
        let documents = yaml::parse(
            "fault:\n  - driver: nvidia\n    line: \"NVRM: Xid ({device}): {code}, {text}\"\n    keep: 64\n    codes:\n      \"79\": ROBUST_CHANNEL_GPU_HAS_FALLEN_OFF_THE_BUS\n      \"119\": GSP_RPC_TIMEOUT\n",
        )
        .unwrap();
        let (_, map) = &documents[0];
        let faults = parse(map.get("fault").unwrap()).unwrap();
        assert_eq!(faults.len(), 1);
        let fault = &faults[0];
        assert_eq!((fault.driver.as_str(), fault.keep), ("nvidia", 64));
        assert_eq!(
            fault.code("79").map(|c| c.name.as_str()),
            Some("ROBUST_CHANNEL_GPU_HAS_FALLEN_OFF_THE_BUS")
        );
        assert_eq!(
            fault.code("119").map(|c| c.name.as_str()),
            Some("GSP_RPC_TIMEOUT")
        );
        // A code the table doesn't list has no name, and still matches.
        assert_eq!(fault.code("999"), None);
        assert!(fault.line.matches(SPARK).is_some());
    }

    /// The kernel's own lines of a dump, as `pstore::kernels` gives them
    /// from a dump's text (its own tests show it): a fault twice, a line
    /// that fits nothing, and a code the table doesn't list.
    const DUMPED: [&str; 4] = [
        "NVRM: Xid (PCI:000f:01:00): 119, Timeout after 7s of waiting for RPC response from GPU0 GSP!",
        "Unable to handle kernel NULL pointer dereference at virtual address 0000000000000008",
        "NVRM: Xid (PCI:000f:01:00): 119, Timeout after 9s of waiting for RPC response from GPU0 GSP!",
        "NVRM: Xid (PCI:000f:01:00): 999, a code no table lists",
    ];

    #[test]
    fn a_dumps_faults_are_tallied_as_that_crashs_own() {
        let faults = [Fault {
            driver: "nvidia".to_owned(),
            line: Line::parse("NVRM: Xid ({device}): {code}, {text}").unwrap(),
            keep: 64,
            codes: Vec::new(),
        }];
        let crash = "2026-12-18T10:39:44Z";
        let found = tally(&faults, DUMPED, Some(crash));
        let ids: Vec<(&str, u64)> = found
            .iter()
            .map(|tally| (tally.id.as_str(), tally.count))
            .collect();
        assert_eq!(
            ids,
            [
                ("nvidia.PCI:000f:01:00.119@2026-12-18T10:39:44Z", 2),
                ("nvidia.PCI:000f:01:00.999@2026-12-18T10:39:44Z", 1),
            ]
        );
        // The latest line's words.
        assert_eq!(
            found[0].matched.text,
            "Timeout after 9s of waiting for RPC response from GPU0 GSP!"
        );
        // The same lines live: this boot's records, no crash in their IDs.
        assert_eq!(
            tally(&faults, DUMPED, None)[0].id,
            "nvidia.PCI:000f:01:00.119"
        );
        // A device or code with spaces stays one word of the ID.
        assert_eq!(id("sysrq", None, "Show Memory", None), "sysrq.Show_Memory");
    }

    #[test]
    fn a_boot_befores_record_is_told_by_the_first_start_not_the_clock() {
        let faults = [Fault {
            driver: "nvidia".to_owned(),
            line: Line::parse("NVRM: Xid ({device}): {code}, {text}").unwrap(),
            keep: 64,
            codes: Vec::new(),
        }];
        let this_boot = tally(&faults, DUMPED[..1].iter().copied(), None);
        // This boot's clock reads earlier than the stored record's time, as
        // on a board without a battery before its clock is set.
        let at = 1_000;
        let stored = |count| Stored {
            id: "nvidia.PCI:000f:01:00.119".to_owned(),
            count,
            at: 2_000,
        };
        let this_boot: Vec<(Tally, u64)> = this_boot.into_iter().map(|found| (found, at)).collect();
        // The first start this boot: the record is a boot before's, however
        // new its time reads, and this boot's fault is its own record.
        let steps = reconcile(true, &[stored(5)], &this_boot, &[]);
        assert_eq!(
            steps,
            [
                Step::Remove("nvidia.PCI:000f:01:00.119".to_owned()),
                Step::Write {
                    found: this_boot[0].0.clone(),
                    count: 1,
                    at: 1_000,
                },
            ]
        );
        // A start again within the boot: the record is this boot's, however
        // old or new its time reads; one that says the journal's count
        // already is left as it is.
        assert_eq!(reconcile(false, &[stored(1)], &this_boot, &[]), []);
        // One the journal says more of is written, never counted down.
        let mut more = this_boot.clone();
        more[0].0.count = 3;
        assert_eq!(
            reconcile(false, &[stored(1)], &more, &[]),
            [Step::Write {
                found: more[0].0.clone(),
                count: 3,
                at: 2_000,
            }]
        );
        // A dump's record stays while its crash does, on any start, and goes
        // with it.
        let dumped = Stored {
            id: "nvidia.PCI:000f:01:00.119@2026-12-18T10:39:44Z".to_owned(),
            count: 2,
            at: 3_000,
        };
        let crash = ["2026-12-18T10:39:44Z".to_owned()];
        assert_eq!(
            reconcile(true, std::slice::from_ref(&dumped), &[], &crash),
            []
        );
        assert_eq!(
            reconcile(false, std::slice::from_ref(&dumped), &[], &[]),
            [Step::Remove(dumped.id.clone())]
        );
    }

    #[test]
    fn what_a_line_captures_never_breaks_an_id() {
        let line = Line::parse("drv {device}: {code}, {text}").unwrap();
        let matched = line
            .matches("drv dev@1/x#y: 7@gone/up#field, words")
            .unwrap();
        let live = id("drv", matched.device.as_deref(), &matched.code, None);
        assert_eq!(live, "drv.dev_1_x_y.7_gone_up_field");
        // A live record never reads as a dump's, and a dump's crash is what
        // follows its one `@`.
        assert_eq!(crash_of(&live), None);
        let dumped = id(
            "drv",
            matched.device.as_deref(),
            &matched.code,
            Some("2026-12-18T10:39:44Z"),
        );
        assert_eq!(crash_of(&dumped), Some("2026-12-18T10:39:44Z"));
        // An address holds it whole: no `/` or `#` inside.
        assert!(!live.contains(['/', '#']));
        // A part keeps at most PART characters.
        assert_eq!(part(&"x".repeat(PART * 2)).len(), PART);
    }

    #[test]
    fn an_entry_that_isnt_whole_is_refused() {
        for text in [
            "fault: nvidia\n",
            "fault:\n  - line: \"a {code}\"\n    keep: 1\n",
            "fault:\n  - driver: nvidia\n    keep: 1\n",
            "fault:\n  - driver: nvidia\n    line: \"a {code}\"\n",
            "fault:\n  - driver: nvidia\n    line: \"a {code}\"\n    keep: 0\n",
            "fault:\n  - driver: nvidia\n    line: \"a {code}\"\n    keep: many\n",
            "fault:\n  - driver: nv idia\n    line: \"a {code}\"\n    keep: 1\n",
            "fault:\n  - driver: nvidia\n    line: \"a {code}\"\n    keep: 1\n    pattern: x\n",
            "fault:\n  - driver: nvidia\n    line: \"a {code}\"\n    keep: 1\n    codes:\n      - 13\n",
            "fault:\n  - driver: nvidia\n    line: \"a {code}\"\n    keep: 1\n    codes:\n      \"13\":\n        name: a name, as a map\n",
            "fault:\n  - driver: nv@idia\n    line: \"a {code}\"\n    keep: 1\n",
        ] {
            let documents = yaml::parse(text).unwrap();
            let (_, map) = &documents[0];
            assert!(
                parse(map.get("fault").unwrap()).is_err(),
                "{text:?} was taken"
            );
        }
    }
}
