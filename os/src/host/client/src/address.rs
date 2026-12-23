// SPDX-License-Identifier: MPL-2.0

//! Short addresses, as a person types and reads them: `network.Link/eth0`
//! for `network.Link.v1.configuration/eth0`, `cluster.Accepted.effective.schema` for
//! `cluster.Accepted.v1.effective.schema`. One resolver, for the CLI and any
//! client that links this library; what is stored, signed or hashed keeps
//! the full form.
//!
//! A type is `<namespace>.<Kind>.<version>`, then its facets, such as
//! `state` or `schema`. Left out, the version is the latest the node
//! publishes for that kind and those facets; typed, it is kept as typed,
//! and the address resolves with nothing read from the node. Left out, an
//! ID is the one record a kind allows, where it allows one: a `.schema`,
//! and a config kind whose schema names no `name`. Otherwise it stays left
//! out, for a command that lists to list and one that needs a record to
//! refuse.

use std::collections::BTreeMap;

/// What the node publishes of its types, from its `<type>.schema`
/// records: each type, and whether a record of it needs an ID.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Published {
    /// Each type, and whether it takes an ID of its own: `false` for one
    /// that allows only `default`.
    types: BTreeMap<String, bool>,
    /// A family can be browsed even when the node has no bare record.
    subjects: std::collections::BTreeSet<String>,
}

impl Published {
    /// From the node's schema records: each `<type>.schema` record's type
    /// and, where it was read, its text. A type whose text wasn't read is
    /// taken to need an ID.
    pub fn from_schemas<'a>(schemas: impl IntoIterator<Item = (&'a str, Option<&'a str>)>) -> Self {
        let mut types = BTreeMap::new();
        let mut subjects = std::collections::BTreeSet::new();
        for (schema, text) in schemas {
            let Some(r#type) = schema.strip_suffix(".schema") else {
                continue;
            };
            // A config kind whose fields name no `name` has one record,
            // `default`.
            let only = text.is_some_and(|text| config_kind(text) && !takes_id(text));
            types.insert(r#type.to_owned(), !only);
            if store::names::is_type(r#type) {
                subjects.insert(store::names::family(r#type).to_owned());
            }
            // A schema itself is one record, `default`.
            types.insert(schema.to_owned(), false);
        }
        Self { types, subjects }
    }

    fn names(&self) -> impl Iterator<Item = &String> {
        self.types.keys().chain(
            self.subjects
                .iter()
                .filter(|s| !self.types.contains_key(*s)),
        )
    }

    /// A subject is a browsing address. An operation must name a published
    /// endpoint, even if its family has just one visible facet.
    pub fn concrete(&self, address: &str) -> Result<Resolved, String> {
        let found = resolve(address, Some(self))?;
        if self.types.contains_key(&found.r#type) {
            return Ok(found);
        }
        Err(format!(
            "{} names a kind. Choose a published facet.",
            found.r#type
        ))
    }
}

/// Whether `schema`, a type's published schema, is a config kind's: an
/// intent kept until it's replaced.
pub fn config_kind(schema: &str) -> bool {
    let read = store::Read::of(schema.as_bytes());
    read.get("class") == Some("intent") && read.value("lifetime").is_none()
}

/// Whether `schema`, a type's published schema, names a `name` field, so
/// each record of the type takes an ID of its own.
pub fn takes_id(schema: &str) -> bool {
    let Ok(docs) = config::yaml::parse(schema) else {
        return true;
    };
    let [(_, shape)] = docs.as_slice() else {
        return true;
    };
    match shape.get("fields") {
        Some(config::yaml::Value::List(fields)) => fields
            .iter()
            .any(|f| f.get("name").and_then(config::yaml::Value::as_str) == Some("name")),
        None => false,
        _ => true,
    }
}

/// An address resolved: its full type, and its ID if it names one.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub r#type: String,
    pub id: Option<String>,
}

impl Resolved {
    /// Its full namespace, up to the kind.
    pub fn namespace(&self) -> &str {
        store::names::namespace(&self.r#type)
    }
}

/// Order decimal versions numerically without a machine word limit.
fn order(ty: &str) -> (usize, &str) {
    let digits = store::names::versioned(ty)
        .map_or("", |(_, _, v, _)| &v[1..])
        .trim_start_matches('0');
    (digits.len(), digits)
}

/// Whether `r#type` names its version.
pub fn versioned(r#type: &str) -> bool {
    store::names::versioned(r#type).is_some()
}

/// `r#type` without its version.
pub fn unversioned(r#type: &str) -> String {
    let Some((_, _, _, facet)) = store::names::versioned(r#type) else {
        return r#type.to_owned();
    };
    let kind = store::names::qualified_kind(r#type);
    match facet {
        Some(tail) => format!("{kind}.{tail}"),
        None => kind.to_owned(),
    }
}

/// The full address `short` names, from what the node publishes, which a
/// full address, its version typed, doesn't need.
pub fn resolve(short: &str, published: Option<&Published>) -> Result<Resolved, String> {
    let (written, id) = match short.split_once('/') {
        Some((written, id)) => (written, Some(id.to_owned())),
        None => (short, None),
    };
    if id.as_deref() == Some(config::ONLY) {
        return Err(format!("use {written} for the unnamed record"));
    }
    if written.is_empty() || id.as_deref() == Some("") || written.split('.').count() < 2 {
        return Err(format!(
            "{short:?} is not <namespace>.<Kind>[/<id>], such as network.Link/eth0"
        ));
    }
    let Some(published) = published.filter(|_| !versioned(written)) else {
        if !versioned(written) {
            return Err(format!(
                "{written} names no version, and what the node publishes couldn't be read: give it, such as {}",
                with_version(written)
            ));
        }
        return Ok(Resolved {
            r#type: written.to_owned(),
            id: id.or_else(|| {
                (written.ends_with(".schema")
                    || published.is_some_and(|catalog| catalog.types.get(written) == Some(&false)))
                .then(|| config::ONLY.to_owned())
            }),
        });
    };
    // The latest version of the kind, with the same facets.
    let mut candidates = published
        .names()
        .filter(|r#type| versioned(r#type) && unversioned(r#type) == written)
        .collect::<Vec<_>>();
    candidates.sort_by_key(|ty| order(ty));
    let latest = candidates.pop();
    if let (Some(a), Some(b)) = (latest, candidates.last())
        && order(a) == order(b)
    {
        return Err(format!(
            "{written} could be {a} or {b}. Name the exact version."
        ));
    }
    let Some(r#type) = latest else {
        let namespace = store::names::namespace(written);
        let theirs: Vec<String> = published
            .names()
            .filter(|r#type| store::names::namespace(r#type) == namespace)
            .map(|r#type| unversioned(r#type))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        return Err(match theirs.as_slice() {
            [] => format!("the node publishes no {written}, and nothing in {namespace}"),
            _ => format!(
                "the node publishes no {written}; {namespace} has {}",
                theirs.join(", ")
            ),
        });
    };
    let id =
        id.or_else(|| (published.types.get(r#type) == Some(&false)).then(|| "default".to_owned()));
    Ok(Resolved {
        r#type: r#type.clone(),
        id,
    })
}

/// `written` with a version, for an example.
fn with_version(written: &str) -> String {
    let kind = store::names::qualified_kind(written);
    format!("{kind}.v1{}", &written[kind.len()..])
}

/// The one record `resolved` names, for a command that needs exactly one,
/// or why it names none.
pub fn one(resolved: Resolved) -> Result<(String, String), String> {
    match resolved.id {
        Some(id) => Ok((resolved.r#type, id)),
        None => Err(format!(
            "{} takes an ID: name one, such as {}/<id>",
            unversioned(&resolved.r#type),
            unversioned(&resolved.r#type)
        )),
    }
}

/// The short form of `r#type` and `id`, as a person reads it: the
/// version left out where it is the latest the node publishes, and the ID
/// where it is the one record the type allows.
pub fn short(r#type: &str, id: Option<&str>, published: &Published) -> String {
    let bare = unversioned(r#type);
    let latest = resolve(&bare, Some(published)).ok();
    let written = match &latest {
        Some(latest) if latest.r#type == r#type => bare,
        _ => r#type.to_owned(),
    };
    match id {
        Some(config::ONLY)
            if latest.is_none_or(|latest| latest.r#type != r#type || latest.id.is_none()) =>
        {
            r#type.to_owned()
        }
        Some(config::ONLY) | None => written,
        Some(id) => format!("{written}/{id}"),
    }
}

/// A browsing name may refer to a whole family. A short document name
/// must instead resolve to an actual declaration.
pub fn document_on_node(
    endpoint: &crate::endpoint::Endpoint,
    short: &str,
) -> Result<String, String> {
    on_node_as(endpoint, short, true)
}

/// `short` in full, `<type>[/<id>]`, reading which types the node has,
/// once, only if it names no version.
pub fn on_node(endpoint: &crate::endpoint::Endpoint, short: &str) -> Result<String, String> {
    on_node_as(endpoint, short, false)
}

fn on_node_as(
    endpoint: &crate::endpoint::Endpoint,
    short: &str,
    document: bool,
) -> Result<String, String> {
    let written = short.split_once('/').map_or(short, |(written, _)| written);
    let published = match versioned(written) {
        true => None,
        false => {
            let mut node = endpoint.connect(None).map_err(|err| err.to_string())?;
            let types = node.reader().catalog(None).map_err(|err| err.to_string())?;
            Some(Published::from_schemas(
                types
                    .iter()
                    .map(|entry| (entry.collection.r#type.as_str(), None)),
            ))
        }
    };
    let resolved = match (document, published.as_ref()) {
        (true, Some(catalog)) => catalog.concrete(short)?,
        _ => resolve(short, published.as_ref())?,
    };
    Ok(match resolved.id {
        Some(id) => store::Key::of(&resolved.r#type, &id).to_string(),
        None => resolved.r#type,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> Published {
        Published::from_schemas([
            (
                "network.Link.v1.configuration.schema",
                Some(
                    "class: intent\ndescription: a link\nfields:\n  - name: name\n    type: text\n",
                ),
            ),
            (
                "network.Link.v2.configuration.schema",
                Some(
                    "class: intent\ndescription: a link\nfields:\n  - name: name\n    type: text\n",
                ),
            ),
            ("network.Link.v1.state.schema", Some("class: state\n")),
            (
                "network.Hostname.v1.configuration.schema",
                Some("class: intent\ndescription: the name\nfields:\n  - name: hostname\n"),
            ),
            (
                "node.Reboot.v1.action.schema",
                Some("class: intent\nlifetime: 3600\n"),
            ),
            ("cluster.Accepted.v1.effective.schema", None),
        ])
    }

    fn full(short: &str) -> (String, Option<String>) {
        let resolved = resolve(short, Some(&node())).unwrap();
        (resolved.r#type, resolved.id)
    }

    #[test]
    fn nested_kinds_resolve_and_shorten_within_their_own_namespace() {
        let published = Published::from_schemas([
            ("lab.Link.v9.state.schema", None),
            ("lab.tools.Link.v1.state.schema", None),
            ("lab.tools.Link.v2.state.schema", None),
        ]);
        let found = resolve("lab.tools.Link.state/a", Some(&published)).unwrap();
        assert_eq!(found.namespace(), "lab.tools");
        assert_eq!(found.r#type, "lab.tools.Link.v2.state");
        assert_eq!(
            short(&found.r#type, Some("a"), &published),
            "lab.tools.Link.state/a"
        );
        assert_eq!(
            with_version("lab.tools.Link.state"),
            "lab.tools.Link.v1.state"
        );
        assert_eq!(
            unversioned("lab.tools.Link.v1.state.schema"),
            "lab.tools.Link.state.schema"
        );
    }

    #[test]
    fn a_short_address_comes_to_the_latest_version_and_the_one_record() {
        let id = |id: &str| Some(id.to_owned());
        assert_eq!(
            full("network.Link.configuration/eth0"),
            ("network.Link.v2.configuration".into(), id("eth0"))
        );
        assert_eq!(
            full("network.Link.configuration"),
            ("network.Link.v2.configuration".into(), None)
        );
        assert_eq!(
            full("network.Link.state/eth0"),
            ("network.Link.v1.state".into(), id("eth0"))
        );
        assert_eq!(
            full("network.Hostname.configuration"),
            ("network.Hostname.v1.configuration".into(), id("default"))
        );
        assert_eq!(
            full("node.Reboot.action"),
            ("node.Reboot.v1.action".into(), None)
        );
        assert_eq!(
            full("cluster.Accepted.effective.schema"),
            ("cluster.Accepted.v1.effective.schema".into(), id("default"))
        );
        // Typed in full, as typed, and nothing read from the node.
        assert_eq!(
            resolve("network.Link.v1.configuration/eth0", None).unwrap(),
            Resolved {
                r#type: "network.Link.v1.configuration".into(),
                id: id("eth0")
            }
        );
    }

    #[test]
    fn a_short_address_prints_back_as_it_was_typed() {
        let node = node();
        for short in [
            "network.Link.configuration/eth0",
            "network.Link.state/eth0",
            "network.Hostname.configuration",
            "cluster.Accepted.effective.schema",
        ] {
            let resolved = resolve(short, Some(&node)).unwrap();
            assert_eq!(
                super::short(&resolved.r#type, resolved.id.as_deref(), &node),
                short
            );
        }
        // A kind the node only observes, by its state's schema.
        let observed = Published::from_schemas([("storage.Disk.v1.state.schema", None)]);
        assert_eq!(
            super::short("storage.Disk.v1", None, &observed),
            "storage.Disk"
        );
        // An older version keeps its version.
        assert_eq!(
            super::short("network.Link.v1.configuration", Some("eth0"), &node),
            "network.Link.v1.configuration/eth0"
        );
    }

    #[test]
    fn what_cant_be_resolved_says_why() {
        let node = node();
        assert_eq!(
            resolve("network.Bond/bond0", Some(&node)).unwrap_err(),
            "the node publishes no network.Bond; network has network.Hostname, network.Hostname.configuration, network.Hostname.configuration.schema, network.Link, network.Link.configuration, network.Link.configuration.schema, network.Link.state, network.Link.state.schema"
        );
        assert!(
            resolve("storage.Disk", Some(&node))
                .unwrap_err()
                .contains("nothing in storage")
        );
        assert!(
            resolve("network.Link.configuration", None)
                .unwrap_err()
                .contains("network.Link.v1.configuration")
        );
        assert_eq!(
            one(resolve("network.Link", Some(&node)).unwrap()).unwrap_err(),
            "network.Link takes an ID: name one, such as network.Link/<id>"
        );
        assert!(resolve("network/", Some(&node)).is_err());
    }

    #[test]
    fn store_rendered_config_kind_schemas_read_the_same() {
        let named = "class: intent\npermanent: yes\ndescription: \"a revocation: refuses what it signs\"\ntype: map\nfields:\n  - name: name\n    type: text\n    required: true\n    description: any name\n";
        let singleton = "class: intent\ndescription: \"whether this node is for practice: drills may run\"\ntype: map\nfields:\n  - name: drills\n    type: bool\n    required: true\n    description: whether drills may run\n";
        assert!(config_kind(named));
        assert!(takes_id(named));
        assert!(config_kind(singleton));
        assert!(!takes_id(singleton));
    }
}

#[cfg(test)]
mod comparisons {
    use super::*;
    use std::fmt::Write;

    #[test]
    fn address_decisions() {
        let mut rows = String::from("layout\tmask\treverse\tquery\tlatest\tconcrete\n");
        let base = "lab.remote.Gauge";
        for (i, facet) in ["state", "result", "telemetry", "reading"]
            .iter()
            .enumerate()
        {
            for mask in 0..16 {
                for reverse in [false, true] {
                    let mut publications = vec![
                        format!("{base}.v2.schema"),
                        format!("{base}.v2.{facet}.schema"),
                        format!("{base}.v10.{facet}.schema"),
                        format!("{base}.v3.check.schema"),
                        format!("lab.Gauge.v99.{facet}.schema"),
                        "lab.remote.Other.v99.schema".to_owned(),
                    ]
                    .into_iter()
                    .enumerate()
                    .filter(|(bit, _)| *bit >= 4 || mask & (1 << bit) != 0)
                    .map(|(_, s)| s)
                    .collect::<Vec<_>>();
                    if reverse {
                        publications.reverse();
                    }
                    let catalog =
                        Published::from_schemas(publications.iter().map(|s| (s.as_str(), None)));
                    for (query, written) in [
                        ("subject", base.to_owned()),
                        ("primary", format!("{base}.{facet}")),
                        ("other", format!("{base}.check")),
                    ] {
                        let asked = format!("{written}/eth0:10.0.0.1/24");
                        let found = resolve(&asked, Some(&catalog)).ok();
                        let actual = catalog.concrete(&asked).is_ok();
                        let version = found
                            .as_ref()
                            .and_then(|r| store::names::versioned(&r.r#type))
                            .map_or("-", |(_, _, v, _)| v);
                        if let Some(r) = &found {
                            assert_eq!(r.id.as_deref(), Some("eth0:10.0.0.1/24"));
                            assert_eq!(short(&r.r#type, r.id.as_deref(), &catalog), asked);
                            assert_eq!(
                                actual,
                                publications.contains(&format!("{}.schema", r.r#type))
                            );
                        } else {
                            assert!(!actual);
                        }
                        writeln!(
                            rows,
                            "{}\t{mask}\t{reverse}\t{query}\t{version}\t{actual}",
                            i + 1
                        )
                        .unwrap();
                    }
                }
            }
        }
        if let Some(out) = std::env::var_os("ADDRESS_OUT") {
            std::fs::write(out, rows).unwrap();
        }
    }

    #[test]
    fn a_shortcut_cannot_drop_an_old_id_or_choose_between_equal_versions() {
        let schema = Some("class: intent\nfields:\n  - name: up\n    type: bool\n");
        let node = Published::from_schemas([
            ("lab.Link.v1.configuration.schema", schema),
            ("lab.Link.v2.configuration.schema", schema),
            ("lab.Link.v1000000000000000000000.telemetry.schema", None),
            ("lab.Link.v99.telemetry.schema", None),
            ("lab.Link.v3.check.schema", None),
            ("lab.Link.v03.check.schema", None),
        ]);
        let ty = "lab.Link.v1.configuration";
        let written = short(ty, Some("default"), &node);
        assert_eq!(written, "lab.Link.v1.configuration");
        assert_eq!(
            resolve(&written, Some(&node)).unwrap().id.as_deref(),
            Some("default")
        );
        assert_eq!(
            short("lab.Link.v2.configuration", Some("default"), &node),
            "lab.Link.configuration"
        );
        assert!(resolve("lab.Link.check", Some(&node)).is_err());
        assert!(node.concrete("lab.Link/default").is_err());
        assert_eq!(
            resolve("lab.Link", Some(&node)).unwrap().r#type,
            "lab.Link.v1000000000000000000000"
        );
    }
}
