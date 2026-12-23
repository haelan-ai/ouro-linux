// SPDX-License-Identifier: MPL-2.0

//! What a part asks of the kernel: its declaration's `kernel` list, and
//! the same lines in `src/machine/kernel/kspp` and a board's `kconfig`. Each is a
//! config line, as `src/machine/kernel/config` has them, or a command-line option:
//!
//! ```text
//! kernel:
//!   - CONFIG_DM_VERITY=y
//!   - "# CONFIG_MODULES is not set"
//!   - CONFIG_DEFAULT_MMAP_MIN_ADDR=65536
//!   - "cmdline slab_nomerge or # CONFIG_SLAB_MERGE_DEFAULT is not set"
//! ```
//!
//! `cmdline` names options, every one of which must be on the command
//! line, then, after `or`, a config line that does the same, if one does.
//! The build checks the union of every source against the config it
//! resolved and the image's command line, and ships it in the image, at
//! [`PATH`], each with who asked (`from`), and `away` for one
//! `src/machine/kernel/config` names under "Away from what's asked" (see
//! [`encode`]), so the node can check the kernel it runs.

use std::collections::BTreeMap;

/// Where the image keeps what its parts ask of the kernel.
pub const PATH: &str = "/etc/kernel/requirements";

/// Arguments for the OS share the build's product prefix. Linux and driver
/// options such as `console` and `page_alloc.shuffle` keep their own names.
pub const PREFIX: &str = concat!(env!("CLI"), ".");

/// A component's option on the kernel command line, by its name within
/// the OS. Match the whole key so another component's option cannot match.
pub fn argument<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    line.split_whitespace().find_map(|word| {
        let (key, value) = word.strip_prefix(PREFIX)?.split_once('=')?;
        (key == name).then_some(value)
    })
}

/// One thing asked of the kernel.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Requirement {
    /// A config option, `CONFIG_<NAME>`, with the value asked: `y`, `m`, a
    /// number or a quoted string, or `n` for not set.
    Option { name: String, value: String },
    /// Options on the command line, each `name` or `name=value`, or else a
    /// config option that does the same.
    Parameter {
        options: Vec<String>,
        or: Option<(String, String)>,
    },
}

impl Requirement {
    /// `line` as a requirement, or what's wrong with it.
    pub fn parse(line: &str) -> Result<Self, String> {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("cmdline ") {
            let (options, or) = match rest.split_once(" or ") {
                Some((options, or)) => (options, Some(option(or)?)),
                None => (rest, None),
            };
            let options: Vec<String> = options.split_whitespace().map(str::to_owned).collect();
            if options.is_empty() {
                return Err(format!("{line:?} names no command-line option"));
            }
            return Ok(Self::Parameter { options, or });
        }
        let (name, value) = option(line)?;
        Ok(Self::Option { name, value })
    }

    /// As a line: a config line as `src/machine/kernel/config` has it, or
    /// `cmdline <options>[ or <config line>]`.
    pub fn line(&self) -> String {
        match self {
            Self::Option { name, value } => config_line(name, value),
            Self::Parameter { options, or } => {
                let mut line = format!("cmdline {}", options.join(" "));
                if let Some((name, value)) = or {
                    line.push_str(&format!(" or {}", config_line(name, value)));
                }
                line
            }
        }
    }

    /// Whether it holds for `config`, the options a resolved config sets,
    /// and `cmdline`, the command line's options; `None` when it can't be
    /// told without the config and `config` is `None`.
    pub fn holds(&self, config: Option<&Config>, cmdline: &[&str]) -> Option<bool> {
        match self {
            Self::Option { name, value } => Some(config?.holds(name, value)),
            Self::Parameter { options, or } => {
                if options
                    .iter()
                    .all(|option| cmdline.contains(&option.as_str()))
                {
                    return Some(true);
                }
                match or {
                    Some((name, value)) => Some(config?.holds(name, value)),
                    None => Some(false),
                }
            }
        }
    }
}

/// `CONFIG_<NAME>=<value>` or `# CONFIG_<NAME> is not set` as its name and
/// value, `n` for not set.
fn option(line: &str) -> Result<(String, String), String> {
    let line = line.trim();
    let (name, value) = match line
        .strip_prefix("# ")
        .and_then(|rest| rest.strip_suffix(" is not set"))
    {
        Some(name) => (name, "n"),
        None => line
            .split_once('=')
            .ok_or_else(|| format!("{line:?} is neither a config line nor cmdline <options>"))?,
    };
    let named = name.strip_prefix("CONFIG_").is_some_and(|rest| {
        !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    });
    if !named
        || value.is_empty()
        || (value.contains(char::is_whitespace) && !value.starts_with('"'))
    {
        return Err(format!(
            "{line:?} is neither a config line nor cmdline <options>"
        ));
    }
    Ok((name.to_owned(), value.to_owned()))
}

/// A config option and its value as a config line.
fn config_line(name: &str, value: &str) -> String {
    if value == "n" {
        format!("# {name} is not set")
    } else {
        format!("{name}={value}")
    }
}

/// A resolved config's options, by name, with their values.
#[derive(Clone, Debug, Default)]
pub struct Config(BTreeMap<String, String>);

impl Config {
    /// The options `text`, a resolved `.config`, sets.
    pub fn parse(text: &str) -> Self {
        Self(
            text.lines()
                .filter_map(|line| line.split_once('='))
                .filter(|(name, _)| name.starts_with("CONFIG_"))
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect(),
        )
    }

    /// The value `name` has, if it's set.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.0
            .get(name)
            .map(String::as_str)
            .filter(|&value| value != "n")
    }

    /// Whether `name` has `value`: `n` holds when it's unset or absent, and
    /// a string matches with or without its quotes.
    fn holds(&self, name: &str, value: &str) -> bool {
        match (self.value(name), value) {
            (None, "n") => true,
            (Some(have), want) => have == want || have.trim_matches('"') == want.trim_matches('"'),
            (None, _) => false,
        }
    }
}

/// A requirement as the image ships it: who asked, and whether
/// `src/machine/kernel/config` names it as a departure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub requirement: Requirement,
    /// Who asked: `kspp`, a board (`src/machine/boards/<name>`), init, or a part by its
    /// declaration's name.
    pub sources: Vec<String>,
    /// Named under "Away from what's asked": a departure with a reason.
    pub away: bool,
}

/// `asked` as [`PATH`]'s text, YAML: `requirements`, a list, each its
/// `requirement` (a line as `src/machine/kernel/config` has it, or
/// `cmdline <options>[ or <config line>]`), who asked it (`from`), and
/// `away: true` for a departure. Sorted, the config options by name and
/// then the command line's, each one's sources by name, so the text is
/// the same whatever order `asked` came in.
pub fn encode(asked: &[Asked]) -> String {
    use yaml::Value;
    let mut lines: Vec<(&Requirement, bool, Vec<&str>)> = asked
        .iter()
        .map(|asked| {
            let mut sources: Vec<&str> = asked.sources.iter().map(String::as_str).collect();
            sources.sort_unstable();
            (&asked.requirement, asked.away, sources)
        })
        .collect();
    lines.sort();
    let items = lines
        .into_iter()
        .map(|(requirement, away, sources)| {
            let mut fields = vec![
                ("requirement".to_owned(), Value::Scalar(requirement.line())),
                (
                    "from".to_owned(),
                    Value::List(
                        sources
                            .into_iter()
                            .map(|source| Value::Scalar(source.to_owned()))
                            .collect(),
                    ),
                ),
            ];
            if away {
                fields.push(("away".to_owned(), Value::Scalar("true".to_owned())));
            }
            Value::Map(fields)
        })
        .collect();
    yaml::render(&Value::Map(vec![(
        "requirements".to_owned(),
        Value::List(items),
    )]))
}

/// [`PATH`]'s text as what was asked, or what's wrong with it.
pub fn decode(text: &str) -> Result<Vec<Asked>, String> {
    use yaml::Value;
    let mut documents = yaml::parse(text).map_err(|why| format!("it is not YAML: {why}"))?;
    let items = match documents.pop() {
        Some((_, Value::Map(fields))) if documents.is_empty() => {
            if let Some((key, _)) = fields.iter().find(|(key, _)| key != "requirements") {
                return Err(format!("{key} isn't a key the requirements have"));
            }
            match Value::Map(fields).get("requirements") {
                Some(Value::List(items)) => items.clone(),
                None => Vec::new(),
                Some(_) => return Err("requirements isn't a list".to_owned()),
            }
        }
        None => Vec::new(),
        Some(_) => return Err("it is one document".to_owned()),
    };
    items
        .iter()
        .map(|item| {
            let requirement = item
                .get("requirement")
                .and_then(Value::as_str)
                .ok_or("a requirement says what it requires")?;
            let sources = match item.get("from") {
                Some(Value::List(sources)) => sources
                    .iter()
                    .map(|source| source.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
                    .ok_or("from lists who asked")?,
                _ => return Err(format!("{requirement:?} doesn't say who asked")),
            };
            let away = match item.get("away").and_then(Value::as_str) {
                None => false,
                Some("true") => true,
                Some(other) => return Err(format!("away is true or left out, not {other}")),
            };
            Ok(Asked {
                requirement: Requirement::parse(requirement)?,
                sources,
                away,
            })
        })
        .collect()
}

/// What a config option's `actual` says while the node can't read its
/// config: `/proc/config.gz` needs IKCONFIG and a gzip inflater.
const UNVERIFIED: &str = "unverified at runtime";

/// The records to publish, each type's by ID, and the condition's status
/// and reason, for `asked` against the command line `cmdline`.
pub struct Held {
    pub options: BTreeMap<String, String>,
    pub parameters: BTreeMap<String, String>,
    pub status: bool,
    pub reason: String,
}

/// `asked` held against `cmdline`, the running kernel's.
pub fn hold(asked: &[Asked], cmdline: &str) -> Held {
    let words: Vec<&str> = cmdline.split_whitespace().collect();
    // Each option's asks, and each command-line requirement, by ID.
    let mut options: BTreeMap<&str, Vec<&Asked>> = BTreeMap::new();
    let mut parameters = BTreeMap::new();
    let mut failing = Vec::new();
    let mut unverified = 0;
    for asked in asked {
        match &asked.requirement {
            Requirement::Option { name, .. } => {
                options.entry(name.as_str()).or_default().push(asked)
            }
            Requirement::Parameter { options: named, or } => {
                let first = &named[0];
                let id = first
                    .split_once('=')
                    .map_or(first.as_str(), |(name, _)| name);
                let holds = asked.requirement.holds(None, &words);
                let actual: Vec<&str> = named
                    .iter()
                    .map(|option| {
                        let name = option
                            .split_once('=')
                            .map_or(option.as_str(), |(name, _)| name);
                        words
                            .iter()
                            .copied()
                            .find(|word| {
                                word.split_once('=').map_or(*word, |(have, _)| have) == name
                            })
                            .unwrap_or("absent")
                    })
                    .collect();
                let wanted = asked.requirement.line();
                let mut spec = vec![
                    format!("wanted={}", wanted.trim_start_matches("cmdline ")),
                    format!("sources={}", asked.sources.join(",")),
                ];
                if asked.away {
                    spec.push("away=yes".to_owned());
                }
                spec.push(format!("actual={}", actual.join(" ")));
                let holds = match holds {
                    Some(true) => "true",
                    Some(false) => "false",
                    // Not on the command line, and its config alternative
                    // can't be read.
                    None => {
                        debug_assert!(or.is_some());
                        "unverified"
                    }
                };
                if holds == "false" && !asked.away {
                    failing.push(format!("{wanted} ({})", asked.sources.join(", ")));
                }
                spec.push(format!("holds={holds}"));
                spec.push("source=kernel".to_owned());
                parameters.insert(id.to_owned(), spec.join("\n"));
            }
        }
    }
    let options = options
        .into_iter()
        .map(|(name, asks)| {
            let mut spec = Vec::new();
            for asked in asks.iter().filter(|asked| !asked.away) {
                if let Requirement::Option { value, .. } = &asked.requirement {
                    spec.push(format!("wanted={value}"));
                    spec.push(format!("sources={}", asked.sources.join(",")));
                }
            }
            for asked in asks.iter().filter(|asked| asked.away) {
                if let Requirement::Option { value, .. } = &asked.requirement {
                    spec.push(format!("away={value} from {}", asked.sources.join(",")));
                }
            }
            spec.push(format!("actual={UNVERIFIED}"));
            spec.push("holds=unverified".to_owned());
            spec.push("source=kernel".to_owned());
            unverified += 1;
            (name.to_owned(), spec.join("\n"))
        })
        .collect();
    let (status, reason) = if failing.is_empty() {
        (
            true,
            format!(
                "every command-line option asked holds; {unverified} config options are \
                 unverified at runtime (the build checked them)"
            ),
        )
    } else {
        (
            false,
            format!("the command line lacks {}", failing.join(", ")),
        )
    };
    Held {
        options,
        parameters,
        status,
        reason,
    }
}
