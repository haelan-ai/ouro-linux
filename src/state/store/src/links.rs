// SPDX-License-Identifier: MPL-2.0

//! Links: a value that is the address of something else. A field says so in
//! its schema with one mark, `link`, as it says its unit, so readers find
//! links from schemas, never from field names in code. Backlinks are the
//! same links read the other way by a reader; nothing writes them, and the
//! store enforces none: a link whose target is gone is a link to nothing.
//!
//! The mark has three values:
//! - `link: record`: the value is a record's address,
//!   `<namespace>/<type>/<id>`, or `<type>/<id>`, whose namespace is the
//!   type's complete namespace prefix; either may end in `#<field>`, and an ID of `*`
//!   means every record of the type.
//! - `link: condition`: the value is a condition, `<namespace>/<name>`.
//! - `link: <type>`, such as `link: history.Change.v1.state`: the value is the ID
//!   of a record of that type, in the namespace its type names.
//!
//! On a list field the mark speaks of each item. A value that is no address,
//! such as `source: kernel`, is simply no link.
//!
//! A marked value is hidden from a reader that may not read its target
//! (`hide`), which changes the record's bytes for that reader. So a field
//! that a signature or a quote covers is marked only where every reader
//! that checks it may read the target; else hiding breaks the check, as it
//! would for a cluster result's `member`, which stays unmarked.

use crate::Key;

/// The schema key that marks a field as holding addresses.
pub const MARK: &str = "link";

/// The schema key that marks a config kind's field as naming the intents a
/// document of the kind lets a program act on for it, and the permission it
/// grants on each: `grants: x`. Read with [`marked`], at any depth.
pub const GRANTS: &str = "grants";

/// What a field's `link` mark says its values are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    Record,
    Condition,
    /// The ID of a record of this type.
    Type(String),
}

/// What a link points to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Address {
    /// A record, and one of its fields when it names one.
    Record { key: Key, field: Option<String> },
    /// Every record of a type.
    Every { namespace: String, r#type: String },
    /// A namespace's condition.
    Condition { namespace: String, name: String },
}

impl Mark {
    /// `text` as a mark, or none if it is no mark's value ([`is_mark`]).
    pub fn parse(text: &str) -> Option<Mark> {
        let text = text.trim();
        if !is_mark(text) {
            return None;
        }
        Some(match text {
            "record" => Mark::Record,
            "condition" => Mark::Condition,
            r#type => Mark::Type(r#type.to_owned()),
        })
    }
}

/// Whether `text` is a link mark's value: `record`, `condition`, or a
/// type's name ([`is_type`]). The one rule, in a `const` so a Rust
/// constant that marks a field is held to it at build time.
pub const fn is_mark(text: &str) -> bool {
    same(text, "record") || same(text, "condition") || is_type(text)
}

pub use crate::names::is_type;

/// Whether `a` and `b` are the same text, in a `const`.
const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut at = 0;
    while at < a.len() {
        if a[at] != b[at] {
            return false;
        }
        at += 1;
    }
    true
}

/// `value` as `mark` says to read it, or none if it is no address.
pub fn address(mark: &Mark, value: &str) -> Option<Address> {
    match mark {
        Mark::Record => record(value),
        Mark::Condition => condition(value),
        Mark::Type(r#type) => {
            (!value.is_empty() && !value.contains(char::is_whitespace)).then(|| Address::Record {
                key: Key::new(namespace_of(r#type), r#type, value),
                field: None,
            })
        }
    }
}

/// `value` as any address a list of them may hold, as a condition's source
/// does: a record, a field of one, every record of a type, or a condition.
pub fn any(value: &str) -> Option<Address> {
    record(value).or_else(|| condition(value))
}

/// `value` as a record's address: `<namespace>/<type>/<id>`, or
/// `<type>/<id>`, whose namespace is the type's complete namespace prefix; either may end
/// in `#<field>` (a field holds no `/`), and an ID of `*`, with no field,
/// is every record of the type. A namespace may contain dots. A type has
/// two or more dotted words of letters and digits, so a facet's type
/// (`network.Link.v1.state.schema`) and a namespace's schema
/// (`network.schema`) are read too. An ID may hold `/` and `:`; one that
/// holds `#` or is `*` can't be addressed as a record.
pub fn record(value: &str) -> Option<Address> {
    let (address, field) = match value.rsplit_once('#') {
        Some((address, field)) if !field.is_empty() && !field.contains('/') => {
            (address, Some(field.to_owned()))
        }
        Some(_) => return None,
        None => (value, None),
    };
    let (first, rest) = address.split_once('/')?;
    // A namespace may end in "schema". Its full record addresses and
    // conditions remain distinct from a parent namespace's sole schema.
    let (namespace, r#type, id) = if first.ends_with(".schema") && matches!(rest, "default" | "*")
        || !crate::names::is_namespace(first) && first.contains('.')
    {
        (namespace_of(first), first, rest)
    } else {
        let (r#type, id) = rest.split_once('/')?;
        (first, r#type, id)
    };
    if namespace.is_empty() || !dotted(r#type) || id.is_empty() {
        return None;
    }
    if id == "*" {
        return field.is_none().then(|| Address::Every {
            namespace: namespace.to_owned(),
            r#type: r#type.to_owned(),
        });
    }
    Some(Address::Record {
        key: Key::new(namespace, r#type, id),
        field,
    })
}

/// `text` as one record's key, written as it displays,
/// `<namespace>/<type>/<id>`: a plain record, with no field, not every
/// record of a type, and not the short `<type>/<id>`.
pub fn key(text: &str) -> Option<Key> {
    if !crate::names::is_namespace(text.split_once('/')?.0) {
        return None;
    }
    match record(text)? {
        Address::Record { key, field: None }
            if key.namespace == text.split_once('/')?.0
                && (!key.namespace.contains('.') || namespace_of(&key.r#type) == key.namespace) =>
        {
            Some(key)
        }
        _ => None,
    }
}

/// `text` as an expression's reference, `<type>/<id>#<field>`, as config
/// writes one inside `${…}`: the namespace is the type's complete namespace prefix, the
/// ID runs to the last `#`, and the field is what follows; each is there.
/// The expression decides which types it may read.
pub fn reference(text: &str) -> Option<Address> {
    let (r#type, rest) = text.split_once('/')?;
    let (id, field) = rest.rsplit_once('#')?;
    if r#type.is_empty() || id.is_empty() || field.is_empty() {
        return None;
    }
    Some(Address::Record {
        key: Key::new(namespace_of(r#type), r#type, id),
        field: Some(field.to_owned()),
    })
}

/// Whether `text` is two or more dotted words of letters and digits, as
/// every type in an address is.
fn dotted(text: &str) -> bool {
    text.contains('.')
        && text
            .split('.')
            .all(|word| !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// `value` as a condition, `<namespace>/<name>`: each a word of letters,
/// digits, `-` and `_`.
pub fn condition(value: &str) -> Option<Address> {
    let (namespace, name) = value.split_once('/')?;
    let word = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    ((word(namespace) || crate::names::is_namespace(namespace)) && word(name)).then(|| {
        Address::Condition {
            namespace: namespace.to_owned(),
            name: name.to_owned(),
        }
    })
}

/// The full namespace before the kind.
fn namespace_of(r#type: &str) -> &str {
    crate::names::namespace(r#type)
}

impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Address::Record { key, field: None } => write!(f, "{key}"),
            Address::Record {
                key,
                field: Some(field),
            } => write!(f, "{key}#{field}"),
            Address::Every { namespace, r#type } => write!(f, "{namespace}/{type}/*"),
            Address::Condition { namespace, name } => write!(f, "{namespace}/{name}"),
        }
    }
}

impl Address {
    /// The address without its namespace, which is its type's complete namespace prefix:
    /// `<type>/<id>` with `#<field>` when it names one, as an expression's
    /// reference and the short form are written; a condition as it is.
    pub fn short(&self) -> String {
        // Only where the namespace is the type's complete namespace prefix can it be left
        // out and read back the same; else the full form.
        let own = |namespace: &str, r#type: &str| namespace_of(r#type) == namespace;
        match self {
            Address::Record { key, field: None } if own(&key.namespace, &key.r#type) => {
                format!("{}/{}", key.r#type, key.id)
            }
            Address::Record {
                key,
                field: Some(field),
            } if own(&key.namespace, &key.r#type) => format!("{}/{}#{field}", key.r#type, key.id),
            Address::Every { namespace, r#type } if own(namespace, r#type) => format!("{type}/*"),
            _ => self.to_string(),
        }
    }
}

/// One step of the way to a marked field: a field of a map, by name, or
/// every item of a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Field(String),
    Items,
}

/// The marks `shape`'s fields carry, each with the way to its field from
/// the record's top: a field of a map, at any depth, the fields of the maps
/// in a list included, as far as the shape names fields. A mark on a list
/// of text speaks of each item.
pub fn marks(shape: &yaml::Value) -> Vec<(Vec<Step>, Mark)> {
    marked(shape, MARK)
        .into_iter()
        .filter_map(|(way, text)| Some((way, Mark::parse(&text)?)))
        .collect()
}

/// What the fields of `shape` marked with `key` say, each with the way to
/// its field, walked as [`marks`] walks `link`: any mark a schema gives a
/// field that holds a value or a list of values, such as `grants`.
pub fn marked(shape: &yaml::Value, key: &str) -> Vec<(Vec<Step>, String)> {
    let mut out = Vec::new();
    walk(shape, key, &mut Vec::new(), &mut out);
    out
}

fn walk(shape: &yaml::Value, key: &str, at: &mut Vec<Step>, out: &mut Vec<(Vec<Step>, String)>) {
    let Some(yaml::Value::List(fields)) = shape.get("fields") else {
        return;
    };
    for field in fields {
        let Some(name) = field.get("name").and_then(yaml::Value::as_str) else {
            continue;
        };
        at.push(Step::Field(name.to_owned()));
        if holds_address(field)
            && let Some(mark) = field.get(key).and_then(yaml::Value::as_str)
        {
            out.push((at.clone(), mark.to_owned()));
        }
        // A map's own fields, and the fields of the maps in a list.
        walk(field, key, at, out);
        if let Some(items) = field.get("items") {
            at.push(Step::Items);
            walk(items, key, at, out);
            at.pop();
        }
        at.pop();
    }
}

/// Whether a published field can hold an address: a value, or a list of
/// values; not a map, nor a list of maps or of lists, whose marks would say
/// nothing.
pub fn holds_address(field: &yaml::Value) -> bool {
    let kind = |shape: &yaml::Value| {
        shape
            .get("type")
            .and_then(yaml::Value::as_str)
            .map(str::to_owned)
    };
    match kind(field).as_deref() {
        Some("map") => false,
        Some("list") => field
            .get("items")
            .is_none_or(|items| !matches!(kind(items).as_deref(), Some("map" | "list"))),
        _ => true,
    }
}

/// A record's links: each marked field's value that is an address, as the
/// way to it and the address, a list's items each; `values` are its
/// fields, `shape` its type's schema. The way is the field's name at the
/// top, and below, its path, with each list item's place:
/// `turns[2].record`. A path is the reader's own view, not an identity:
/// an item hidden from one reader moves every place after it, so a path is
/// never stored, nor compared across readers.
pub fn links(shape: &yaml::Value, values: &[(String, yaml::Value)]) -> Vec<(String, Address)> {
    let mut out = Vec::new();
    for (way, mark) in marks(shape) {
        out.extend(
            at(values, &way)
                .into_iter()
                .filter_map(|(path, text)| Some((path, address(&mark, &text)?))),
        );
    }
    out
}

/// The text a record's `values` hold at `way`: the field's value, or each
/// item of a list of values, with its path as [`links`] gives it.
pub fn at(values: &[(String, yaml::Value)], way: &[Step]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    gather(values, way, String::new(), &mut out);
    out
}

fn gather(
    values: &[(String, yaml::Value)],
    path: &[Step],
    at: String,
    out: &mut Vec<(String, String)>,
) {
    let Some((Step::Field(name), rest)) = path.split_first() else {
        return;
    };
    let Some((_, value)) = values.iter().find(|(field, _)| field == name) else {
        return;
    };
    let at = if at.is_empty() {
        name.clone()
    } else {
        format!("{at}.{name}")
    };
    match (rest, value) {
        ([], yaml::Value::Scalar(text)) => out.push((at, text.clone())),
        ([], yaml::Value::List(items)) => out.extend(
            items
                .iter()
                .filter_map(yaml::Value::as_str)
                .map(|item| (at.clone(), item.to_owned())),
        ),
        ([Step::Items, rest @ ..], yaml::Value::List(items)) => {
            for (n, item) in items.iter().enumerate() {
                if let yaml::Value::Map(fields) = item {
                    gather(fields, rest, format!("{at}[{n}]"), out);
                }
            }
        }
        (rest @ [Step::Field(_), ..], yaml::Value::Map(fields)) => {
            gather(fields, rest, at, out);
        }
        _ => {}
    }
}

/// `values` without each link `hidden` says to hide: a field whose one
/// value it hides goes from the map that holds it, and a list loses each
/// item it hides; at any depth, the rest of a map or a list's item
/// stays, and a map or an item left with no field goes as well, so what
/// is served still reads back as the type's shape. What the reader can't
/// read isn't named to it.
pub fn hide(
    shape: &yaml::Value,
    values: &mut Vec<(String, yaml::Value)>,
    hidden: &dyn Fn(&Address) -> bool,
) -> bool {
    let mut changed = false;
    for (path, mark) in marks(shape) {
        let hides = |text: &str| address(&mark, text).is_some_and(|a| hidden(&a));
        changed |= strip(values, &path, &hides);
    }
    changed
}

fn strip(
    values: &mut Vec<(String, yaml::Value)>,
    path: &[Step],
    hides: &dyn Fn(&str) -> bool,
) -> bool {
    let Some((Step::Field(name), rest)) = path.split_first() else {
        return false;
    };
    let mut changed = false;
    values.retain_mut(|(field, value)| {
        if field != name {
            return true;
        }
        match (rest, value) {
            ([], yaml::Value::Scalar(text)) if hides(text) => {
                changed = true;
                false
            }
            ([], yaml::Value::List(items)) => {
                let before = items.len();
                items.retain(|item| !item.as_str().is_some_and(hides));
                changed |= items.len() != before;
                true
            }
            ([Step::Items, rest @ ..], yaml::Value::List(items)) => {
                // An item left with no field goes, as a hidden value does:
                // YAML has no way to write an empty map in a list.
                items.retain_mut(|item| match item {
                    yaml::Value::Map(fields) => {
                        let stripped = strip(fields, rest, hides);
                        changed |= stripped;
                        !(stripped && fields.is_empty())
                    }
                    _ => true,
                });
                true
            }
            (rest @ [Step::Field(_), ..], yaml::Value::Map(fields)) => {
                // A map left with no field goes too: written, it would read
                // back as no value.
                let stripped = strip(fields, rest, hides);
                changed |= stripped;
                !(stripped && fields.is_empty())
            }
            _ => true,
        }
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every form in use reads, and writes back byte for byte: a record's
    /// address in full and short, a field of one, every record of a type, a
    /// facet's type and a namespace's schema, an expression's reference, a
    /// key, and a condition. An ID holding `#` or being `*` can't be
    /// addressed as a record.
    #[test]
    fn every_form_reads_and_writes_back() {
        for full in [
            "network/network.Link.v1.state/eth0",
            "network/network.Address.v1.state/lo:127.0.0.1/8",
            "kernel/kernel.Card.v1.state/0008:01:00.0",
            "config/config.Expanded.v1/network.Link.v1.configuration/eth0",
            "network/network.Link.v1.reflex.schema/default",
            "network/network.Link.v1.state.schema/default",
            "network/network.schema/default",
            "time/time.Sync.v1.state/default#synced",
            "node/node.Program.v1.state/*",
        ] {
            assert_eq!(record(full).map(|a| a.to_string()).as_deref(), Some(full));
        }
        for short in [
            "inference.Ask.v1/1797263245.10",
            "inference.Investigation.v1.state/bd0fc01c",
            "network.Address.v1.state/eth0:10.0.2.15/24",
            "network.Link.v1.configuration/eth0",
        ] {
            let read = record(short).unwrap();
            assert_eq!(read.short(), short);
            let Address::Record { key, .. } = &read else {
                panic!("{short} is a record");
            };
            assert_eq!(key.namespace, short.split('.').next().unwrap());
        }
        for (expression, full) in [
            (
                "storage.Disk.v1.state/vda#size",
                "storage/storage.Disk.v1.state/vda#size",
            ),
            (
                "network.Address.v1.state/eth0:10.0.2.15/24#address",
                "network/network.Address.v1.state/eth0:10.0.2.15/24#address",
            ),
        ] {
            let read = reference(expression).unwrap();
            assert_eq!(read.short(), expression);
            assert_eq!(read.to_string(), full);
        }
        assert_eq!(
            key("network/network.Address.v1.state/lo:127.0.0.1/8").map(|k| k.to_string()),
            Some("network/network.Address.v1.state/lo:127.0.0.1/8".into())
        );
        for no_key in [
            "network.Link.v1.configuration/eth0",
            "time/time.Sync.v1.state/default#synced",
            "node/node.Program.v1.state/*",
            "a.x/b.C.v1/c",
        ] {
            assert_eq!(key(no_key), None, "{no_key}");
        }
        // A namespace that isn't its type's complete namespace prefix keeps the full form,
        // so what short wrote reads back as the same key.
        let program = record("init/node.Program.v1.state/config").unwrap();
        assert_eq!(program.short(), "init/node.Program.v1.state/config");
        assert_eq!(record(&program.short()), Some(program));
        assert_eq!(
            condition("storage/opened")
                .map(|a| a.to_string())
                .as_deref(),
            Some("storage/opened")
        );
    }

    #[test]
    fn nested_names_round_trip_as_keys_links_and_conditions() {
        let full = "lab.tools.remote/lab.tools.remote.Test.v1.state/a/b";
        let short = "lab.tools.remote.Test.v1.state/a/b";
        let read = record(full).unwrap();
        assert_eq!(read.short(), short);
        assert_eq!(record(short), Some(read));
        assert_eq!(key(full).unwrap().namespace, "lab.tools.remote");
        assert_eq!(key(short), None);
        assert_eq!(
            any("lab.tools.remote/ready"),
            Some(Address::Condition {
                namespace: "lab.tools.remote".into(),
                name: "ready".into()
            })
        );
        assert!(Mark::parse("lab.tools.remote.Test.v1.state").is_some());
        assert_eq!(
            reference("lab.tools.remote.Test.v1/a#ok")
                .unwrap()
                .to_string(),
            "lab.tools.remote/lab.tools.remote.Test.v1/a#ok"
        );
        assert_eq!(
            record("lab.tools.remote.schema/default")
                .unwrap()
                .to_string(),
            "lab.tools.remote/lab.tools.remote.schema/default"
        );
    }

    #[test]
    fn a_namespace_ending_in_schema_still_has_records_and_conditions() {
        let ns = "lab.tools.schema";
        let ty = "lab.tools.schema.Test.v1.state";
        let full = format!("{ns}/{ty}/a/b");
        assert_eq!(key(&full), Some(Key::new(ns, ty, "a/b")));
        assert_eq!(record(&full), record(&format!("{ty}/a/b")));
        assert_eq!(
            any(&format!("{ns}/ready")),
            condition(&format!("{ns}/ready"))
        );
        for id in ["default", "*", "default#description"] {
            let short = format!("{ns}/{id}");
            assert_eq!(record(&short), record(&format!("lab.tools/{short}")));
            let nested = format!("{ns}.schema/{id}");
            assert_eq!(record(&nested), record(&format!("{ns}/{nested}")));
        }
    }

    #[test]
    fn the_three_forms_read_and_what_is_no_address_is_no_link() {
        let link = Address::Record {
            key: Key::new("network", "network.Link.v1.state", "eth0"),
            field: None,
        };
        assert_eq!(record("network/network.Link.v1.state/eth0"), Some(link));
        let routed = record("network/network.Address.v1.state/eth0:10.0.2.15/24").unwrap();
        assert_eq!(
            routed.to_string(),
            "network/network.Address.v1.state/eth0:10.0.2.15/24"
        );
        assert_eq!(
            record("time/time.Sync.v1.state/default#synced")
                .unwrap()
                .to_string(),
            "time/time.Sync.v1.state/default#synced"
        );
        assert_eq!(
            record("node/node.Program.v1.state/*"),
            Some(Address::Every {
                namespace: "node".into(),
                r#type: "node.Program.v1.state".into()
            })
        );
        assert_eq!(
            address(&Mark::Condition, "network/online"),
            Some(Address::Condition {
                namespace: "network".into(),
                name: "online".into()
            })
        );
        assert_eq!(
            address(&Mark::Type("history.Change.v1.state".into()), "42")
                .unwrap()
                .to_string(),
            "history/history.Change.v1.state/42"
        );
        for none in [
            "kernel",
            "",
            "a/b",
            "network/eth0/x",
            "network/network.Link.v1.state/",
            "x/network.Link.v1.configuration/*#up",
        ] {
            assert_eq!(record(none), None, "{none}");
        }
        assert_eq!(
            any("node/ready").map(|a| a.to_string()),
            Some("node/ready".into())
        );
        assert_eq!(any("kernel"), None);
        for refused in [
            "records",
            "Network.Link.v1",
            "network.link.v1",
            "network.Link.1",
            "network.Link.v1.spec",
        ] {
            assert_eq!(Mark::parse(refused), None, "{refused}");
        }
        assert_eq!(
            Mark::parse("inference.Model.v1.configuration"),
            Some(Mark::Type("inference.Model.v1.configuration".into()))
        ); // One rule: what parses is what `is_mark` takes, the const a build
        // checks with.
        for text in [
            "record",
            "condition",
            "network.Link.v1.configuration",
            "network.Link.v1.state",
            "history.Change.v12",
            "records",
            "Network.Link.v1",
            "network.link.v1",
            "network.Link.1",
            "network.Link.v1.spec",
            "network.Link.v",
            "network..v1",
            "network.Link.v1.state.x",
            "",
        ] {
            assert_eq!(Mark::parse(text).is_some(), is_mark(text), "{text}");
        }
    }

    fn shape() -> yaml::Value {
        let schema = "description: a test\nfields:\n  - name: up\n    type: text\n    description: whether\n  - name: model\n    type: text\n    link: inference.Model.v1.configuration\n    description: its model\n  - name: unmet\n    type: list\n    link: condition\n    description: what it waits on\n  - name: source\n    type: text\n    link: record\n    description: its cause\n";
        yaml::parse(schema).unwrap().pop().unwrap().1
    }

    fn values() -> Vec<(String, yaml::Value)> {
        let text =
            "up: yes\nmodel: guide\nunmet:\n  - network/online\n  - node/ready\nsource: kernel\n";
        match yaml::parse(text).unwrap().pop().unwrap().1 {
            yaml::Value::Map(values) => values,
            _ => unreachable!(),
        }
    }

    #[test]
    fn a_records_links_are_its_marked_fields_values() {
        let links: Vec<(String, String)> = links(&shape(), &values())
            .into_iter()
            .map(|(field, address)| (field, address.to_string()))
            .collect();
        assert_eq!(
            links,
            [
                (
                    "model".to_owned(),
                    "inference/inference.Model.v1.configuration/guide".to_owned()
                ),
                ("unmet".to_owned(), "network/online".to_owned()),
                ("unmet".to_owned(), "node/ready".to_owned()),
            ]
        );
    }

    /// A type whose marks sit inside a map and inside the maps of a list.
    fn nested() -> yaml::Value {
        let schema = "description: a test\nfields:\n  - name: run\n    type: map\n    fields:\n      - name: model\n        type: text\n        link: inference.Model.v1.configuration\n        description: its model\n      - name: note\n        type: text\n        description: a note\n    description: how it ran\n  - name: turns\n    type: list\n    items:\n      type: map\n      fields:\n        - name: record\n          type: text\n          link: record\n          description: what it read\n        - name: said\n          type: text\n          description: what it said\n    description: each turn\n  - name: source\n    type: text\n    link: record\n    description: its cause\n";
        yaml::parse(schema).unwrap().pop().unwrap().1
    }

    fn nested_values() -> Vec<(String, yaml::Value)> {
        let text = "run:\n  model: guide\n  note: fine\nturns:\n  - record: network/network.Link.v1.state/eth0\n    said: up\n  - said: nothing read\n  - record: trust/trust.Recovery.v1.secret/default\n    said: tried\nsource: kernel\n";
        match yaml::parse(text).unwrap().pop().unwrap().1 {
            yaml::Value::Map(values) => values,
            _ => unreachable!(),
        }
    }

    #[test]
    fn a_mark_inside_a_map_or_a_lists_maps_is_a_link_with_its_path() {
        let ways: Vec<Vec<Step>> = marks(&nested()).into_iter().map(|(way, _)| way).collect();
        assert_eq!(
            ways,
            [
                vec![Step::Field("run".into()), Step::Field("model".into())],
                vec![
                    Step::Field("turns".into()),
                    Step::Items,
                    Step::Field("record".into())
                ],
                vec![Step::Field("source".into())],
            ]
        );
        let links: Vec<(String, String)> = links(&nested(), &nested_values())
            .into_iter()
            .map(|(at, address)| (at, address.to_string()))
            .collect();
        assert_eq!(
            links,
            [
                (
                    "run.model".to_owned(),
                    "inference/inference.Model.v1.configuration/guide".to_owned()
                ),
                (
                    "turns[0].record".to_owned(),
                    "network/network.Link.v1.state/eth0".to_owned()
                ),
                (
                    "turns[2].record".to_owned(),
                    "trust/trust.Recovery.v1.secret/default".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn a_nested_link_the_reader_cant_read_is_hidden_and_the_rest_of_its_item_stays() {
        let mut values = nested_values();
        let hidden = |address: &Address| matches!(address, Address::Record { key, .. } if key.namespace == "trust" || key.namespace == "inference");
        assert!(hide(&nested(), &mut values, &hidden));
        let text = yaml::render(&yaml::Value::Map(values));
        assert_eq!(
            text,
            "run:\n  note: fine\nturns:\n  - record: network/network.Link.v1.state/eth0\n    said: up\n  - said: nothing read\n  - said: tried\nsource: kernel\n"
        );
    }

    /// A list item whose only field is hidden, and a map field whose only
    /// field is hidden, go: YAML can't write an empty map in a list, and a
    /// bare key reads back as no value. What is served still reads back as
    /// the type's shape.
    #[test]
    fn hiding_that_empties_a_map_takes_the_map_out() {
        let schema = "description: a test\nfields:\n  - name: run\n    type: map\n    fields:\n      - name: model\n        type: text\n        link: inference.Model.v1.configuration\n        description: its model\n    description: how it ran\n  - name: turns\n    type: list\n    items:\n      type: map\n      fields:\n        - name: record\n          type: text\n          link: record\n          description: what it read\n    description: each turn\n  - name: up\n    type: text\n    description: whether\n";
        let shape = yaml::parse(schema).unwrap().pop().unwrap().1;
        let text = "run:\n  model: guide\nturns:\n  - record: trust/trust.Recovery.v1.secret/default\n  - record: network/network.Link.v1.state/eth0\nup: yes\n";
        let yaml::Value::Map(mut values) = yaml::parse(text).unwrap().pop().unwrap().1 else {
            unreachable!()
        };
        let hidden = |address: &Address| matches!(address, Address::Record { key, .. } if key.namespace == "trust" || key.namespace == "inference");
        assert!(hide(&shape, &mut values, &hidden));
        let served = yaml::render(&yaml::Value::Map(values));
        assert_eq!(
            served,
            "turns:\n  - record: network/network.Link.v1.state/eth0\nup: yes\n"
        );
        let checked = crate::described::shape(schema).unwrap();
        assert_eq!(crate::described::refused(served.as_bytes(), &checked), None);
        // Every item of a list hidden: the list is served empty, a bare
        // key, which reads back as unset, as any empty list does today.
        let text = "turns:\n  - record: trust/trust.Recovery.v1.secret/default\nup: yes\n";
        let yaml::Value::Map(mut values) = yaml::parse(text).unwrap().pop().unwrap().1 else {
            unreachable!()
        };
        assert!(hide(&shape, &mut values, &hidden));
        let served = yaml::render(&yaml::Value::Map(values));
        assert_eq!(served, "turns:\nup: yes\n");
        assert_eq!(crate::described::refused(served.as_bytes(), &checked), None);
    }

    /// A `grants` mark is held as `link` is: refused where no field can
    /// name an intent, and refused unless it says `x`.
    #[test]
    fn a_grants_mark_is_held_where_a_link_is() {
        let field = |rest: &str| {
            format!(
                "description: a test\nfields:\n  - name: intents\n{rest}    description: what it grants\n"
            )
        };
        assert!(
            crate::described::fields(&field(
                "    type: list\n    items:\n      type: text\n    grants: x\n"
            ))
            .is_ok()
        );
        assert_eq!(
            crate::described::fields(&field("    type: map\n    grants: x\n    fields:\n      - name: one\n        type: text\n        description: one\n")),
            Err("a grants mark sits where no field can name an intent: on a map, on a list of maps or of lists, or under items: alone".to_owned())
        );
        assert_eq!(
            crate::described::fields(&field("    type: text\n    grants: w\n")),
            Err("grants: w grants nothing: a grants mark says x".to_owned())
        );
    }

    /// A schema with marks that doesn't read is refused for that, not for
    /// where a mark sits.
    #[test]
    fn a_schema_that_doesnt_read_is_refused_for_that() {
        let twice = "description: a test\nfields:\n  - name: peer\n    type: text\n    link: record\n    link: record\n    description: its peer\n";
        assert_eq!(
            crate::described::fields(twice),
            Err("the schema doesn't read as YAML, so its link marks can't be checked".to_owned())
        );
    }

    /// A mark on a map, on a list of maps, or under `items:` alone says
    /// nothing, and marks() doesn't give it.
    #[test]
    fn a_mark_that_would_say_nothing_is_no_mark() {
        let schema = "description: a test\nfields:\n  - name: run\n    type: map\n    link: record\n    fields:\n      - name: x\n        type: text\n        description: x\n    description: a map\n  - name: turns\n    type: list\n    link: record\n    items:\n      type: map\n      link: record\n      fields:\n        - name: y\n          type: text\n          description: y\n    description: a list of maps\n";
        let shape = yaml::parse(schema).unwrap().pop().unwrap().1;
        assert!(marks(&shape).is_empty());
    }

    #[test]
    fn a_link_the_reader_cant_read_is_hidden_and_an_unlinked_value_stays() {
        let mut values = values();
        let hidden = |address: &Address| {
            matches!(address, Address::Condition { namespace, .. } if namespace == "network")
                || matches!(address, Address::Record { key, .. } if key.namespace == "inference")
        };
        assert!(hide(&shape(), &mut values, &hidden));
        let text = yaml::render(&yaml::Value::Map(values));
        assert_eq!(text, "up: yes\nunmet:\n  - node/ready\nsource: kernel\n");
    }
}
