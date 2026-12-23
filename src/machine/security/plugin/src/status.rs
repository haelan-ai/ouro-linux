// SPDX-License-Identifier: MPL-2.0

//! How each program init starts is doing, as init says it in a file of
//! its own under `/run/node/run/init/`, named after the program: one YAML
//! document of its fields (`program`, `state`, `pid`, `restarts`, `exit`,
//! `cgroup`, `memory-max`, `cpu-max`, and `extension` for a program an
//! extension carries), which the node program reads into
//! `node.Program.v1.state`.

use yaml::Value;

/// Where init keeps each program's status file.
pub const DIR: &str = "/run/node/run/init";

/// A status file's text: `fields`, in order, each a text, written through
/// YAML's own writer, so no value can break the file.
pub fn encode(fields: &[(&str, String)]) -> String {
    yaml::render(&Value::Map(
        fields
            .iter()
            .map(|(name, value)| ((*name).to_owned(), Value::Scalar(value.clone())))
            .collect(),
    ))
}

/// The text `name` holds in `text`, a status file or a record made from
/// one, such as `node.Program.v1.state`: none if it isn't YAML or holds no
/// such text.
pub fn field(text: &[u8], name: &str) -> Option<String> {
    let mut documents = yaml::parse(&String::from_utf8_lossy(text)).ok()?;
    let (_, value) = documents.pop()?;
    value.get(name)?.as_str().map(str::to_owned)
}

/// Where init says how loading each of the image's modules went.
pub const MODULES: &str = "/run/node/run/modules";

/// How loading one module went, as [`MODULES`] says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Module {
    /// Its file, as the image's module order names it.
    pub file: String,
    /// Whether it loaded.
    pub loaded: bool,
    /// Why not, if it didn't.
    pub reason: String,
}

/// [`MODULES`]' text: `modules`, a list, each its `file`, its `state`,
/// `loaded` or `failed`, and a failed one's `reason`.
pub fn encode_modules(modules: &[Module]) -> String {
    let items = modules
        .iter()
        .map(|module| {
            let mut fields = vec![
                ("file".to_owned(), Value::Scalar(module.file.clone())),
                (
                    "state".to_owned(),
                    Value::Scalar(if module.loaded { "loaded" } else { "failed" }.to_owned()),
                ),
            ];
            if !module.loaded && !module.reason.is_empty() {
                fields.push(("reason".to_owned(), Value::Scalar(module.reason.clone())));
            }
            Value::Map(fields)
        })
        .collect();
    yaml::render(&Value::Map(vec![(
        "modules".to_owned(),
        Value::List(items),
    )]))
}

/// What [`encode_modules`] wrote, or why it isn't that.
pub fn decode_modules(text: &str) -> Result<Vec<Module>, String> {
    let mut documents = yaml::parse(text).map_err(|why| format!("it is not YAML: {why}"))?;
    let Some((_, value)) = documents.pop() else {
        return Ok(Vec::new());
    };
    let Some(Value::List(items)) = value.get("modules") else {
        return Err("it has no modules list".to_owned());
    };
    items
        .iter()
        .map(|item| {
            let field = |name: &str| item.get(name).and_then(Value::as_str).unwrap_or_default();
            let loaded = match field("state") {
                "loaded" => true,
                "failed" => false,
                other => {
                    return Err(format!(
                        "a module's state is loaded or failed, not {other:?}"
                    ));
                }
            };
            Ok(Module {
                file: field("file").to_owned(),
                loaded,
                reason: field("reason").to_owned(),
            })
        })
        .collect()
}
