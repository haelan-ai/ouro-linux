// SPDX-License-Identifier: MPL-2.0

//! The facts plugin's config and records: the kind it owns, `Source`,
//! where each source is, and the devices a source's records describe.
//! None of it touches the network or a file, so it builds and is tested
//! on any computer; the plugin itself, in `main.rs`, reads the sources.
//!
//! A source is an outside system that knows about machines, such as an
//! inventory, a CMDB or NetBox, exported as records:
//!
//! ```yaml
//! name: node-1
//! address: 10.0.0.11
//! rack: r12
//! role: storage
//! ```
//!
//! one YAML document per device. Each becomes `facts.Device.v1.state/<name>`,
//! its fields as `key=value` lines, which config reads through expressions,
//! such as `${facts.Device.v1.state/node-1#rack}`, and agents read like any
//! other state.

use config::{
    Document,
    owner::Owner,
    schema::{Check, Field, Shape},
};

/// The namespace the plugin owns, which its declaration names.
pub const NAMESPACE: &str = "facts";

/// The one config kind: where facts come from.
pub const SOURCE: &str = "facts.Source.v1";

/// What the plugin found at each source.
pub const SOURCE_STATE: &str = "facts.Source.v1.state";

/// One device, as a source describes it.
pub const DEVICE_STATE: &str = "facts.Device.v1.state";

pub const SOURCE_SPEC: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "any name for the source, such as inventory",
    },
    Field {
        name: "from",
        shape: Shape::Check(&FROM),
        required: true,
        description: "where its records are: file:// and a path, such as a file the facts extension carries, or http:// and a host and path",
    },
]);

/// Where a source's records are: a URL whose scheme picks how they are read.
const FROM: Check = Check {
    format: "file-or-http-url",
    check: |text| location(text).map(drop),
    prefix: |text| {
        !text.contains(char::is_whitespace)
            && ["file:///", "http://"]
                .iter()
                .any(|scheme| scheme.starts_with(text) || text.starts_with(scheme))
    },
};

/// The owner of the `facts` namespace.
pub fn owner() -> Owner {
    Owner::new(
        &NAMESPACE_DESCRIBED,
        &[const {
            config::schema::Kind::new(
                SOURCE,
                "a source the facts example reads devices from",
                &SOURCE_SPEC,
            )
        }],
    )
}

/// Where a source's records are read from. A new kind of source is a new
/// variant here and in `main.rs`'s reader, and nothing else changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Location {
    /// A file on the node, such as one inside the facts extension, signed
    /// and verified with the release that carries it.
    File(String),
    /// An HTTP server: its host, port and path. Plain HTTP proves nothing
    /// about who answered, so use it only where the network is trusted.
    Http {
        host: String,
        port: u16,
        path: String,
    },
}

/// The location `url` names, or why it names none.
pub fn location(url: &str) -> Result<Location, String> {
    if let Some(path) = url.strip_prefix("file://") {
        return match path.starts_with('/') && !path.contains("/../") {
            true => Ok(Location::File(path.to_owned())),
            false => Err(format!("{url}: a file:// URL names an absolute path")),
        };
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return Err(format!("{url} is neither a file:// nor an http:// URL"));
    };
    let (authority, path) = match rest.find('/') {
        Some(slash) => (&rest[..slash], &rest[slash..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (
            host,
            port.parse::<u16>()
                .map_err(|_| format!("{url}: {port} isn't a port"))?,
        ),
        None => (authority, 80),
    };
    if host.is_empty() || url.contains(char::is_whitespace) {
        return Err(format!("{url} names no host"));
    }
    Ok(Location::Http {
        host: host.to_owned(),
        port,
        path: path.to_owned(),
    })
}

/// Each `Source` document's name and location.
pub fn sources(documents: &[Document]) -> Vec<(String, Location)> {
    documents
        .iter()
        .filter(|d| d.kind == "Source")
        .filter_map(|d| {
            let name = d.name.clone()?;
            let from = location(d.spec.get("from")?.as_str()?).ok()?;
            Some((name, from))
        })
        .collect()
}

/// The devices `text` describes, each its name and its state's spec, as
/// YAML, its last field naming the source as its cause; or why the records can't be
/// read. A device's name becomes its record's ID, so it is kept to
/// letters, digits, `.`, `_` and `-`.
pub fn devices(text: &str, source: &str) -> Result<Vec<(String, String)>, String> {
    let mut devices = Vec::new();
    for (line, record) in config::yaml::parse(text)? {
        let config::yaml::Value::Map(fields) = record else {
            return Err(format!("the record at line {line} isn't a mapping"));
        };
        let field = |key: &str| fields.iter().find(|(k, _)| k == key).map(|(_, v)| v);
        let name = field("name")
            .and_then(config::yaml::Value::as_str)
            .ok_or_else(|| format!("the record at line {line} has no name"))?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(format!(
                "the record at line {line}: {name} can't name a device"
            ));
        }
        let mut spec: Vec<(String, config::yaml::Value)> = Vec::new();
        for (key, value) in fields.iter().filter(|(key, _)| key != "name") {
            let value = value
                .as_str()
                .ok_or_else(|| format!("{name}'s {key} isn't plain text"))?;
            if key.is_empty()
                || key == "source"
                || !key.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
            {
                return Err(format!("{name}: {key} can't be a field's name"));
            }
            spec.push((key.clone(), config::yaml::Value::Scalar(value.to_owned())));
        }
        spec.push((
            "source".to_owned(),
            config::yaml::Value::Scalar(store::Key::of(SOURCE, source).to_string()),
        ));
        devices.push((
            name.to_owned(),
            config::yaml::render(&config::yaml::Value::Map(spec)),
        ));
    }
    Ok(devices)
}

/// Its namespace, described.
pub const NAMESPACE_DESCRIBED: config::schema::Namespace = config::schema::Namespace::new(
    NAMESPACE,
    "facts about machines from outside systems, by source and device",
);

#[cfg(test)]
mod tests;
