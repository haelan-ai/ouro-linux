// SPDX-License-Identifier: MPL-2.0

//! The inference plugin's config, state, text and host-testable encoder.
//! The plugin itself, in `main.rs`, loads checked files on the node.

pub mod encoder;
#[cfg(test)]
mod encoder_fidelity;

use config::{
    Document,
    owner::{Owner, Rule},
    schema::{self, Check, Field, Shape},
    yaml::Value,
};

pub const NAMESPACE: &str = "inference";
pub const MODEL: &str = "inference.Model.v1.configuration";

/// The inference namespace's rules: what a schema can't say.
pub const RULES: [Rule; 1] = [Rule {
    name: "models-read",
    description: "every Model names a file or its parts. At most 32 unique index fields can be assigned to single files",
    kinds: &[MODEL],
    holds: |documents, _| {
        let mut fields = std::collections::BTreeSet::new();
        documents.iter().filter(|d| d.kind == "Model").all(|d| {
            if parts_of(&d.spec).is_none() {
                return false;
            }
            match d.spec.get("index") {
                None => true,
                Some(Value::List(items)) if d.spec.get("sha256").is_some() => {
                    items.iter().all(|v| {
                        v.as_str()
                            .and_then(store::client::recall::selection)
                            .is_some_and(|field| fields.len() < 32 && fields.insert(field))
                    })
                }
                _ => false,
            }
        })
    },
}];

pub const MODEL_SPEC: Shape = Shape::Map(&[
    Field {
        name: "index",
        shape: Shape::List(&Shape::Text),
        required: false,
        description: "live fields for local indexing, each a fully qualified type followed by /field. Requires a single pinned encoder file",
    },
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "any name for the model, such as granite",
    },
    Field {
        name: "sha256",
        shape: Shape::Check(&SHA256),
        required: false,
        description: "the SHA-256 of the model's GGUF file, which names it on the models partition; for a file in parts, parts in its place",
    },
    Field {
        name: "parts",
        shape: Shape::List(&PART_SPEC),
        required: false,
        description: "a GGUF file split in parts, each with its SHA-256 and where to fetch it, in place of sha256 and url; each part is fetched and checked on its own",
    },
    Field {
        name: "system",
        shape: Shape::Text,
        required: false,
        description: "the system turn every chat with it opens with, such as a role to answer in, in place of the model's own",
    },
    Field {
        name: "placement",
        shape: Shape::Choice(&["cpu", "gpu"]),
        required: false,
        description: "where it runs, cpu or gpu. Omission prefers a supported GPU. Encoders run on the CPU.",
    },
    Field {
        name: "context",
        shape: Shape::Integer {
            min: 1,
            max: u32::MAX as i64,
        },
        required: false,
        description: "tokens per conversation or input text, including special tokens. Omit for automatic sizing. A specified value must fit exactly.",
    },
    Field {
        name: "conversations",
        shape: Shape::Integer { min: 1, max: 64 },
        required: false,
        description: "how many conversations it holds at once. Omission gives one. Encoders accept one independent text at a time.",
    },
    Field {
        name: "url",
        shape: Shape::Check(&URL),
        required: false,
        description: "where to fetch the file from if the node hasn't got it; it's kept only if its SHA-256 matches",
    },
]);

/// One part of a model's file.
pub const PART_SPEC: Shape = Shape::Map(&[
    Field {
        name: "sha256",
        shape: Shape::Check(&SHA256),
        required: true,
        description: "the part's SHA-256, which names it on the models partition",
    },
    Field {
        name: "url",
        shape: Shape::Check(&URL),
        required: false,
        description: "where to fetch the part from if the node hasn't got it; it's kept only if its SHA-256 matches",
    },
]);

/// A URL to fetch from: `http://` or `https://`, then a host.
pub const URL: Check = Check {
    format: "url",
    check: |text| {
        let rest = text
            .strip_prefix("http://")
            .or_else(|| text.strip_prefix("https://"));
        match rest {
            Some(rest)
                if !rest.is_empty()
                    && !rest.starts_with('/')
                    && !text.contains(char::is_whitespace) =>
            {
                Ok(())
            }
            _ => Err(format!("{text} is not an http:// or https:// URL")),
        }
    },
    prefix: |text| {
        !text.contains(char::is_whitespace)
            && ["http://", "https://"]
                .iter()
                .any(|scheme| scheme.starts_with(text) || text.starts_with(scheme))
    },
};

/// Where a model runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Cpu,
    Gpu,
}

impl Placement {
    pub fn parse(text: &str) -> Option<Placement> {
        match text {
            "cpu" => Some(Placement::Cpu),
            "gpu" => Some(Placement::Gpu),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Placement::Cpu => "cpu",
            Placement::Gpu => "gpu",
        }
    }
}

/// A SHA-256 in hex: 64 digits, lowercase.
pub const SHA256: Check = Check {
    format: "sha256",
    check: |text| match hex(text) {
        Some(_) => Ok(()),
        None => Err(format!("{text} is not a SHA-256: 64 lowercase hex digits")),
    },
    prefix: |text| schema::begins::hex(text, 64),
};

/// The owner of the `inference` namespace.
pub fn owner() -> Owner {
    Owner::new(&NAMESPACE_DESCRIBED,
        &[
            const { config::schema::Kind::new(MODEL, "a model the node serves: its file by SHA-256, where to fetch it, where it runs, and its system turn", &MODEL_SPEC) },
        ],
    )
    .with_rules(&RULES)
}

/// One part of a model's file: its SHA-256, and where to fetch it from if
/// the node hasn't got it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub sha256: [u8; 32],
    pub url: Option<String>,
}

/// The parts a Model's spec names its file by: its `sha256` and `url` as
/// one part, or its `parts`; none if it names it neither way, or both.
pub fn parts_of(spec: &Value) -> Option<Vec<Part>> {
    let text = |map: &Value, field: &str| match map.get(field) {
        Some(Value::Scalar(text)) => Some(text.clone()),
        _ => None,
    };
    match (text(spec, "sha256"), spec.get("parts")) {
        (Some(sha256), None) => Some(vec![Part {
            sha256: hex(&sha256)?,
            url: text(spec, "url"),
        }]),
        (None, Some(Value::List(parts))) if !parts.is_empty() && text(spec, "url").is_none() => {
            parts
                .iter()
                .map(|part| {
                    Some(Part {
                        sha256: hex(&text(part, "sha256")?)?,
                        url: text(part, "url"),
                    })
                })
                .collect()
        }
        _ => None,
    }
}

/// A model config names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub name: String,
    /// What names it: its file's SHA-256, or its first part's.
    pub sha256: [u8; 32],
    /// Its file's parts, in order: one for a whole file.
    pub parts: Vec<Part>,
    /// The system turn its chats open with, in place of the model's own.
    pub system: Option<String>,
    /// Where it must run, or anywhere it can.
    pub placement: Option<Placement>,
    /// How many conversations it holds at once, each its own sequence.
    pub conversations: usize,
    /// Omission requests automatic sizing at load time.
    pub context: Option<u32>,
}

impl Wanted {
    /// A name may keep its loaded file or share another name's weights
    /// under the same capacity policy. An explicit size pins a promise
    /// that an automatically sized model cannot make on its next load.
    pub fn can_use(
        &self,
        file: [u8; 32],
        placement: Placement,
        context: Option<u32>,
        seats: usize,
    ) -> bool {
        self.sha256 == file
            && self.placement.is_none_or(|p| p == placement)
            && self.context == context
            && self.conversations == seats
    }

    /// Whether one of its parts is the file whose SHA-256 is `sha256`.
    pub fn holds(&self, sha256: &[u8; 32]) -> bool {
        self.parts.iter().any(|part| &part.sha256 == sha256)
    }
}

/// The models the `Model` documents name.
pub fn wanted(documents: &[Document]) -> Vec<Wanted> {
    documents
        .iter()
        .filter(|d| d.kind == "Model")
        .filter_map(|d| {
            let parts = parts_of(&d.spec)?;
            let text = |field: &str| match d.spec.get(field) {
                Some(Value::Scalar(text)) => Some(text.clone()),
                _ => None,
            };
            Some(Wanted {
                name: d.name.clone()?,
                sha256: parts[0].sha256,
                parts,
                system: text("system"),
                placement: text("placement").and_then(|p| Placement::parse(&p)),
                context: text("context").and_then(|n| n.parse().ok()),
                conversations: text("conversations")
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(1),
            })
        })
        .collect()
}

/// 64 lowercase hex digits as the 32 bytes they spell.
pub fn hex(text: &str) -> Option<[u8; 32]> {
    let digits = text.as_bytes();
    if digits.len() != 64
        || !digits
            .iter()
            .all(|d| matches!(d, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let mut bytes = [0; 32];
    for (byte, pair) in bytes.iter_mut().zip(digits.chunks_exact(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(bytes)
}

/// 32 bytes in lowercase hex.
pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The system turn a ChatML template writes as a literal, such as
/// SmolLM2's "You are a helpful AI assistant named SmolLM, trained by
/// Hugging Face". Models are trained with it, and answer poorly without.
pub fn default_system(template: &str) -> Option<&str> {
    let mark = "'<|im_start|>system\n";
    let start = template.find(mark)? + mark.len();
    let rest = &template[start..];
    let system = &rest[..rest.find("<|im_end|>")?];
    (!system.contains(['{', '}', '\''])).then_some(system)
}

/// What a ChatML template's generation prompt writes after the
/// assistant's header whatever it's given, such as Qwen4's `<think>`,
/// and what closes it: the literals before its first condition.
pub fn thinking(template: &str) -> Option<(String, String)> {
    let start = template.find("if add_generation_prompt")?;
    let rest = &template[start..];
    let rest = &rest[rest.find("}")? + 1..];
    let fixed = &rest[..rest.find("{%").unwrap_or(rest.len())];
    let written: String = fixed
        .split('\'')
        .skip(1)
        .step_by(2)
        .collect::<Vec<_>>()
        .concat()
        .replace("\\n", "\n");
    let opens = written.strip_prefix("<|im_start|>assistant\n")?;
    (opens == "<think>").then(|| (opens.to_owned(), "</think>".to_owned()))
}

/// The path of the partition a `storage.Partition.v1.state` record,
/// `spec`, describes, where its label is `label`: none for another.
pub fn labeled(spec: &[u8], label: &str) -> Option<Option<String>> {
    let read = store::Read::of(spec);
    (read.get("partlabel") == Some(label)).then(|| read.get("path").map(str::to_owned))
}

/// What a `storage.Map.v1.result` answer, `spec`, says of the mapping of
/// the tree whose root is `root`: none while it runs, or for another
/// root; else the dm-verity device's number, or why it failed.
pub fn mapped(spec: &[u8], root: &str) -> Option<Result<u32, String>> {
    let read = store::Read::of(spec);
    if read.get("phase") == Some("running") || read.get("root") != Some(root) {
        return None;
    }
    if read.get("phase") == Some("failed") {
        return Some(Err(read
            .get("reason")
            .unwrap_or("no reason given")
            .to_owned()));
    }
    Some(
        read.get("device")
            .and_then(|device| device.strip_prefix("/dev/dm-")?.parse().ok())
            .ok_or_else(|| {
                format!(
                    "the mapping gave no device: {}",
                    String::from_utf8_lossy(spec)
                )
            }),
    )
}

/// What a model's state, `inference.Model.v1.state`, is, and each field
/// it may hold.
pub const MODEL_STATE: config::schema::Described = config::schema::Described::new(
    "inference.Model.v1.state",
    "a model the node serves: where its file comes from, how far it's loaded, and where it runs",
    &MODEL_STATE_FIELDS,
);

/// A model's state record, as the store takes it: what `state` says of
/// it, `<field>=<value>` a line, then its document, `name`, as its cause;
/// a line that carries on the one before (a reason that broke over lines)
/// is that value's next line. Refused, naming it, where a line names a
/// field the type doesn't describe.
pub fn model_state_record(state: &str, name: &str) -> Result<store::Written, String> {
    let mut lines: Vec<(config::schema::Name, String)> = Vec::new();
    for line in state.lines() {
        match (line.split_once('='), lines.last_mut()) {
            (Some((field, value)), _) => {
                let field = MODEL_STATE
                    .named(field)
                    .ok_or_else(|| format!("{} doesn't describe {field}", MODEL_STATE.r#type()))?;
                lines.push((field, value.to_owned()));
            }
            (None, Some((_, value))) => {
                value.push('\n');
                value.push_str(line);
            }
            (None, None) => return Err(format!("{line:?} is no field of a model's state")),
        }
    }
    Ok(MODEL_STATE.write(&lines, &::store::Key::of(MODEL, name).to_string()))
}

/// What a model's state, `inference.Model.v1.state`, says: its fields, as
/// published, `bytes` counting up to `size` while it's fetched.
pub const MODEL_STATE_FIELDS: [config::schema::Observed; 20] = {
    use config::schema::{Nature::*, Observed, Shape};
    const COUNT: Shape = Shape::Integer {
        min: 0,
        max: i64::MAX,
    };
    [
        Observed {
            name: "phase",
            shape: Shape::Text,
            nature: Fact,
            description: "fetching, loading, loaded, or failed",
        },
        Observed {
            name: "sha256",
            shape: Shape::Text,
            nature: Fact,
            description: "the SHA-256 of its GGUF file",
        },
        Observed {
            name: "bytes",
            shape: COUNT,
            nature: Measurement,
            description: "while fetching, the bytes fetched so far; once loaded, the file's",
        },
        Observed {
            name: "tokens-per-second",
            shape: COUNT,
            nature: Measurement,
            description: "how fast it last answered, a token at a time, in tokens a second; on the GPU, once it has",
        },
        Observed {
            name: "parts",
            shape: COUNT,
            nature: Fact,
            description: "how many parts its file is in, each fetched and checked on its own",
        },
        Observed {
            name: "part",
            shape: COUNT,
            nature: Measurement,
            description: "while fetching, the part being fetched, from 1",
        },
        Observed {
            name: "size",
            shape: COUNT,
            nature: Fact,
            description: "while fetching, the whole file's bytes, where its server says",
        },
        Observed {
            name: "reason",
            shape: Shape::Text,
            nature: Fact,
            description: "why it failed",
        },
        Observed {
            name: "architecture",
            shape: Shape::Text,
            nature: Fact,
            description: "the model's architecture, as its file names it, such as llama or qwen3moe",
        },
        Observed {
            name: "operation",
            shape: Shape::Text,
            nature: Fact,
            description: "the operation the loaded model supports, generate or embed",
        },
        Observed {
            name: "dimensions",
            shape: COUNT,
            nature: Fact,
            description: "number of values in an embedding, present only for an encoder",
        },
        Observed {
            name: "parameters",
            shape: COUNT,
            nature: Fact,
            description: "its parameters, as its name counts them: the weights it computes through, not a per-layer embedding table it looks rows up in, nor layers it doesn't run",
        },
        Observed {
            name: "conversations",
            shape: COUNT,
            nature: Fact,
            description: "concurrent conversations or independent encoding requests supported",
        },
        Observed {
            name: "checked",
            shape: Shape::Text,
            nature: Fact,
            description: "when its bytes were checked against its SHA-256: now, as it loaded, or earlier this boot, at the same place on the partition",
        },
        Observed {
            name: "in-use",
            shape: COUNT,
            nature: Measurement,
            description: "number of active conversations or encoding requests",
        },
        Observed {
            name: "active-parameters",
            shape: COUNT,
            nature: Fact,
            description: "those a token is computed through: of a mixture of experts, only the experts each token takes; no input embedding, of which a row is read",
        },
        Observed {
            name: "types",
            shape: Shape::Text,
            nature: Fact,
            description: "the types its tensors are stored in, such as Q4_K,Q6_K,F32",
        },
        Observed {
            name: "reasoning-efforts",
            shape: Shape::Text,
            nature: Fact,
            description: "comma-separated reasoning preferences supported by the loaded chat template, absent when unavailable",
        },
        Observed {
            name: "context",
            shape: COUNT,
            nature: Fact,
            description: "the most tokens a sequence holds",
        },
        Observed {
            name: "placement",
            shape: Shape::Text,
            nature: Fact,
            description: "where it runs, cpu or gpu",
        },
    ]
};

/// `inference.Model.v1.state`'s published schema: `bytes` counts up to
/// `size`, both in bytes.
pub fn model_state_schema() -> String {
    use config::schema::{About, Mark};
    MODEL_STATE.published(
        &[(About::Tab, "Models")],
        &[
            ("bytes", Mark::Progress, "size"),
            ("bytes", Mark::Unit, "bytes"),
            ("size", Mark::Unit, "bytes"),
            // How a console shows a model: a row of its table.
            ("phase", Mark::Shown, "yes"),
            ("phase", Mark::Good, "loaded"),
            ("phase", Mark::Bad, "failed"),
            ("placement", Mark::Shown, "yes"),
            ("parameters", Mark::Shown, "yes"),
            ("active-parameters", Mark::Shown, "yes"),
            ("tokens-per-second", Mark::Shown, "yes"),
            ("bytes", Mark::Shown, "yes"),
            ("reason", Mark::Shown, "yes"),
        ],
    )
}

/// The files on the models partition, each by its SHA-256.
pub const FILE_STATE: &str = "inference.File.v1.state";

/// The files no document in `wanted` names, in the order they go to make
/// room: used longest ago first, by `used`, never used before those, and
/// by SHA-256 among equals.
pub fn evictable(
    files: &[models::Model],
    wanted: &[Wanted],
    used: &std::collections::BTreeMap<[u8; 32], u64>,
    verity: &std::collections::BTreeMap<[u8; 32], Verity>,
) -> Vec<models::Model> {
    // A file's tree goes with it, never before it.
    let trees: Vec<[u8; 32]> = verity
        .iter()
        .filter(|(file, _)| files.iter().any(|f| f.sha256 == **file))
        .map(|(_, verity)| verity.tree)
        .collect();
    let mut unnamed: Vec<models::Model> = files
        .iter()
        .filter(|f| !wanted.iter().any(|w| w.holds(&f.sha256)))
        .filter(|f| !trees.contains(&f.sha256))
        .cloned()
        .collect();
    unnamed.sort_by_key(|f| (used.get(&f.sha256).copied().unwrap_or(0), f.sha256));
    unnamed
}

/// A file read through dm-verity once it has been checked whole: the root
/// its tree comes to, which a full SHA-256 check of the file vouched for
/// when the tree was made, and the file on the partition that holds the
/// tree, by its SHA-256.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verity {
    pub root: [u8; 32],
    pub tree: [u8; 32],
}

impl Verity {
    /// What a file's record says of it: `verity=` and `tree=`.
    pub fn read(text: &str) -> Option<Verity> {
        let record = FILES.read_record(text.as_bytes());
        let field = |field| hex(record.get(field)?);
        Some(Verity {
            root: field(config::field!(FILES, "verity"))?,
            tree: field(config::field!(FILES, "tree"))?,
        })
    }
}

/// A file's record: its size, the documents that name it, and when one
/// last did; and for a file read through dm-verity, its tree's root and
/// the file that holds the tree, or for that file, whose tree it is.
pub fn files_spec(
    file: &models::Model,
    wanted: &[Wanted],
    used: Option<u64>,
    source: &str,
    verity: &std::collections::BTreeMap<[u8; 32], Verity>,
) -> String {
    String::from_utf8_lossy(&files_record(file, wanted, used, source, verity).to_bytes())
        .into_owned()
}

/// The record [`files_spec`] says, as the store takes it.
pub fn files_record(
    file: &models::Model,
    wanted: &[Wanted],
    used: Option<u64>,
    source: &str,
    verity: &std::collections::BTreeMap<[u8; 32], Verity>,
) -> store::Written {
    let names: Vec<&str> = wanted
        .iter()
        .filter(|w| w.holds(&file.sha256))
        .map(|w| w.name.as_str())
        .collect();
    let mut lines = vec![
        (config::field!(FILES, "sha256"), to_hex(&file.sha256)),
        (config::field!(FILES, "bytes"), file.length.to_string()),
    ];
    lines.extend(
        names
            .iter()
            .map(|name| (config::field!(FILES, "named"), (*name).to_owned())),
    );
    lines.push((
        config::field!(FILES, "cached"),
        names.is_empty().to_string(),
    ));
    if let Some(used) = used {
        lines.push((config::field!(FILES, "used"), used.to_string()));
    }
    if let Some(of) = verity.get(&file.sha256) {
        lines.push((config::field!(FILES, "verity"), to_hex(&of.root)));
        lines.push((config::field!(FILES, "tree"), to_hex(&of.tree)));
    }
    if let Some((of, _)) = verity.iter().find(|(_, v)| v.tree == file.sha256) {
        lines.push((config::field!(FILES, "tree-of"), to_hex(of)));
    }
    let cause = match names.first() {
        Some(name) => ::store::Key::of(MODEL, name).to_string(),
        None => source.to_string(),
    };
    FILES.write(&lines, &cause)
}

/// What a file's record says, field by field.
/// A file on the models partition, described.
pub const FILES: config::schema::Described = files_described();

const fn files_described() -> config::schema::Described {
    use config::schema::{Nature::*, Observed, Shape};
    const COUNT: Shape = Shape::Integer {
        min: 0,
        max: i64::MAX,
    };
    const FIELDS: &[Observed] = &[
        Observed {
            name: "sha256",
            shape: Shape::Text,
            nature: Fact,
            description: "the file's SHA-256, which names it on the partition",
        },
        Observed {
            name: "bytes",
            shape: COUNT,
            nature: Fact,
            description: "how many bytes it takes",
        },
        Observed {
            name: "named",
            shape: Shape::List(&Shape::Text),
            nature: Fact,
            description: "each Model document that names it",
        },
        Observed {
            name: "cached",
            shape: Shape::Bool,
            nature: Fact,
            description: "whether no document names it: kept for when one does again, and the first to go, used longest ago first, when a new file needs its room",
        },
        Observed {
            name: "used",
            shape: COUNT,
            nature: Measurement,
            description: "when a document last named it, in seconds since 1970",
        },
        Observed {
            name: "verity",
            shape: Shape::Text,
            nature: Fact,
            description: "the root of its dm-verity tree, made from the bytes a full SHA-256 check passed: once it has one, the file is read through dm-verity, every block checked as it's read, and not hashed whole again",
        },
        Observed {
            name: "tree",
            shape: Shape::Text,
            nature: Fact,
            description: "the file on the partition that holds its dm-verity tree, by its SHA-256",
        },
        Observed {
            name: "tree-of",
            shape: Shape::Text,
            nature: Fact,
            description: "the file whose dm-verity tree this is, by its SHA-256: it goes with that file",
        },
    ];
    config::schema::Described::new(
        "inference.File.v1.state",
        "a file on the models partition: what names it, or that it's only cached, and when it was last used",
        FIELDS,
    )
    .linked(&[("named", "inference.Model.v1.configuration")])
}

pub fn file_state_schema() -> String {
    use config::schema::{About, Mark};
    FILES.published(
        &[(About::Tab, "Models")],
        &[
            ("bytes", Mark::Unit, "bytes"),
            ("bytes", Mark::Shown, "yes"),
            ("named", Mark::Shown, "yes"),
            ("cached", Mark::Shown, "yes"),
            ("used", Mark::Shown, "yes"),
        ],
    )
}

pub mod fetch;
pub mod prefix;
pub mod verification;

/// The inference namespace, described.
pub const NAMESPACE_DESCRIBED: config::schema::Namespace = config::schema::Namespace::new(
    NAMESPACE,
    "the node's models: what it serves and the files it holds",
);

/// Whether every model config names is loaded.
pub const LOADED: config::schema::Condition = config::schema::Condition::new(
    "loaded",
    "every model config names is loaded and ready to serve; the reason names those that aren't",
);

/// A chat format: what opens the conversation, and what goes before a
/// person's turn and after it, which starts the model's.
pub struct Chat {
    /// Settings the template places before the first user message only.
    pub settings: Option<&'static str>,
    /// Some formats let the model choose whether to start deliberation.
    pub opens: Option<u32>,
    /// The template's own system turn, if it writes one.
    pub default_system: Option<String>,
    /// A system turn the template writes first, always, before any other,
    /// such as Qwen4's "Reasoning effort is set to high." (its default).
    pub first: Option<String>,
    /// What the model's turn opens with, after `after`, as the template's
    /// generation prompt writes it, such as `<think>`; and the control
    /// token that closes it, which, inside the model's turn, doesn't end
    /// the turn.
    pub thinking: Option<(String, String)>,
    /// The token that closes the thinking, once the tokenizer says.
    pub closes: Option<u32>,
    /// What goes before a system turn's text and after it.
    pub system: (&'static str, &'static str),
    pub before: &'static str,
    pub after: &'static str,
    /// What goes between the model's end of turn and the next person's.
    pub between: &'static str,
}

impl Chat {
    /// What opens a conversation: the document's system turn, if it gives
    /// one, plain, or else the template's own, if any; each part with
    /// whether it's plain.
    pub fn opening(&self, system: Option<&str>) -> Vec<(String, bool)> {
        let turn = |text: &str, plain: bool| {
            vec![
                (self.system.0.to_owned(), false),
                (text.to_owned(), plain),
                (self.system.1.to_owned(), false),
            ]
        };
        let mut parts = self
            .first
            .as_deref()
            .map(|first| turn(first, false))
            .unwrap_or_default();
        match (system, self.default_system.as_deref()) {
            (Some(text), _) => parts.extend(turn(text, true)),
            (None, Some(text)) => parts.extend(turn(text, false)),
            (None, None) => {}
        }
        if let Some(settings) = self.settings {
            parts.push((settings.to_owned(), false));
        }
        parts
    }

    /// A person's turn after `lead` (the opening, or what goes between
    /// turns), as tokens: `text`, theirs, plain, so a control token written
    /// in it is text and never ends the turn; the format's own markers
    /// read.
    pub fn turn(
        &self,
        tokenizer: &tokenizer::Tokenizer,
        mut lead: Vec<(String, bool)>,
        text: &str,
    ) -> Vec<u32> {
        lead.push((self.before.to_owned(), false));
        lead.push((text.to_owned(), true));
        lead.push((self.after(), false));
        let parts: Vec<tokenizer::Part> = lead
            .iter()
            .map(|(text, plain)| match plain {
                true => tokenizer::Part::Plain(text),
                false => tokenizer::Part::Own(text),
            })
            .collect();
        tokenizer.encode_parts(&parts)
    }

    /// What starts the model's turn: `after`, and the thinking the
    /// template opens it with.
    pub fn after(&self) -> String {
        let opens = self.thinking.as_ref().map_or("", |(open, _)| open);
        format!("{}{opens}", self.after)
    }

    /// Whether `token` ends the model's turn: the end of text or any
    /// control token, but the one that closes its thinking.
    pub fn ends(&self, tokenizer: &tokenizer::Tokenizer, token: u32) -> bool {
        token == tokenizer.eos
            || (tokenizer.is_control(token)
                && self.closes != Some(token)
                && self.opens != Some(token))
    }

    /// Read control IDs from the actual vocabulary, never from user text.
    pub fn controls(&mut self, tokenizer: &tokenizer::Tokenizer) -> Result<(), String> {
        let marker = |name: &str| match tokenizer.encode(name)[..] {
            [token] if tokenizer.is_control(token) => Some(token),
            _ => None,
        };
        if self.settings.is_some() {
            for name in [
                self.system.0,
                self.system.1,
                self.before,
                self.after,
                "[MODEL_SETTINGS]",
                "[/MODEL_SETTINGS]",
                "[THINK]",
                "[/THINK]",
            ] {
                if marker(name).is_none() {
                    return Err(format!("the model has no control token for {name}"));
                }
            }
            self.opens = marker("[THINK]");
            self.closes = marker("[/THINK]");
        } else {
            self.closes =
                self.thinking
                    .as_ref()
                    .and_then(|(_, close)| match tokenizer.encode(close)[..] {
                        [token] => Some(token),
                        _ => None,
                    });
        }
        Ok(())
    }
}

/// The chat format the model's template writes, among those the node
/// knows: ChatML, opening with the system turn the template writes when
/// the document gives none, and Llama 3's.
pub fn chat_format(header: &gguf::Header) -> Option<Chat> {
    let template = header.get("tokenizer.chat_template")?.as_str()?;
    if tokenizer::effort::Effort::nano(Some(template)) {
        return Some(Chat {
            settings: Some(r#"[MODEL_SETTINGS]{"reasoning_effort": "high"}[/MODEL_SETTINGS]"#),
            default_system: None,
            first: None,
            thinking: None,
            opens: None,
            closes: None,
            system: ("[SYSTEM_PROMPT]", "[/SYSTEM_PROMPT]"),
            before: "[INST]",
            after: "[/INST]",
            between: "",
        });
    }
    if template.contains("<|im_start|>") {
        // ChatML, as SmolLM2 and Qwen write it.
        // Without an explicit preference the adapter requests high.
        use tokenizer::effort::Effort;
        return Some(Chat {
            settings: None,
            opens: None,
            default_system: default_system(template).map(str::to_owned),
            first: Effort::has_header(template).then(|| Effort::High.header()),
            thinking: thinking(template),
            closes: None,
            system: ("<|im_start|>system\n", "<|im_end|>\n"),
            before: "<|im_start|>user\n",
            after: "<|im_end|>\n<|im_start|>assistant\n",
            between: "\n",
        });
    }
    if template.contains("<|start_header_id|>") {
        // Llama 3's: headers around each role, <|eot_id|> ending each turn.
        // Its template's own system turn gives today's date, which a node
        // can leave out.
        return Some(Chat {
            settings: None,
            opens: None,
            default_system: None,
            first: None,
            thinking: None,
            closes: None,
            system: (
                "<|start_header_id|>system<|end_header_id|>\n\n",
                "<|eot_id|>",
            ),
            before: "<|start_header_id|>user<|end_header_id|>\n\n",
            after: "<|eot_id|><|start_header_id|>assistant<|end_header_id|>\n\n",
            between: "",
        });
    }
    None
}

/// `parts` of a text as `tokenizer`'s tokens: a control token is read only
/// in a part that isn't plain.
pub fn encoded(
    tokenizer: &tokenizer::Tokenizer,
    parts: &[store::api::inference::Part],
) -> Vec<u32> {
    let parts: Vec<tokenizer::Part> = parts
        .iter()
        .map(|part| match part.plain {
            Some(false) => tokenizer::Part::Own(&part.text),
            // The store refuses a part that doesn't say; plain, were one
            // to come.
            Some(true) | None => tokenizer::Part::Plain(&part.text),
        })
        .collect();
    tokenizer.encode_parts(&parts)
}

#[cfg(test)]
mod tests;
