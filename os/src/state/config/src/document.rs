// SPDX-License-Identifier: MPL-2.0

//! Documents. Each is YAML with two parts: `api`, which names the type of
//! thing it describes, and `spec`, the thing itself. Several documents go
//! in one file, separated by `---`:
//!
//! ```yaml
//! api:
//!   namespace: network
//!   kind: Link
//!   version: v1
//!   facet: configuration
//! spec:
//!   name: eth0
//!   up: true
//! ```
//!
//! The namespace says which plugin owns the document. Together, namespace,
//! kind, version, and facet identify the type `network.Link.v1.configuration`.
//!
//! `spec.name` says which one of several the document is, such as which
//! link. A kind a node has only one of, such as its hostname, has no name:
//! there is nothing to tell it apart from. Its plugin's schema says which
//! kinds are which.
//!
//! An apply changes only the documents it holds: each sets the one with its
//! ID, and the rest stay. To take one out, a document says `delete: true`,
//! with only its name in `spec`, or nothing for a kind without names:
//!
//! ```yaml
//! api:
//!   namespace: network
//!   kind: Address
//!   version: v1
//!   facet: configuration
//! delete: true
//! spec:
//!   name: static
//! ```

use std::fmt;
use store::configuration::{DocumentId, is_facet};

use crate::yaml::{self, Value};

pub use store::configuration::ONLY;

/// One config document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    pub namespace: String,
    pub kind: String,
    pub version: String,
    /// The aspect of the kind, such as `configuration` in
    /// `network.Link.v1.configuration`. A type without a facet has `None`.
    pub facet: Option<String>,
    /// The thing's name, from `spec.name`, if it is one of several.
    pub name: Option<String>,
    /// The whole spec, name included, as written.
    pub spec: Value,
    /// Whether it takes the document with its ID out, instead of setting it.
    pub delete: bool,
}

impl Document {
    /// The type, written as record types are:
    /// `<namespace>.<kind>.<version>`, then `.<facet>` if it has one.
    pub fn r#type(&self) -> String {
        store::configuration::document_type(
            &self.namespace,
            &self.kind,
            &self.version,
            self.facet.as_deref(),
        )
    }

    /// The document's ID: its type, then its name, such as
    /// `network.Link.v1.configuration/eth0`; or, without a name, its type alone, such as
    /// `network.Hostname.v1.configuration`.
    pub fn id(&self) -> String {
        self.key().to_string()
    }

    /// The slot affected by this edit, including a deletion.
    pub fn key(&self) -> store::Key {
        store::Key::of(&self.r#type(), self.record_id())
    }

    /// The ID of the record the document is: its name, or, without one,
    /// [`ONLY`].
    pub fn record_id(&self) -> &str {
        DocumentId::record_id(self.name.as_deref())
    }

    /// The document that takes out the one with `id`, as [`Document::id`]
    /// writes it, such as `network.Address.v1.configuration/static` or
    /// `network.Hostname.v1.configuration`.
    pub fn deletion(id: &str) -> Result<Document, String> {
        let (r#type, name) = DocumentId::parse(id)
            .ok_or_else(|| format!("{id:?} is not <type>[/<name>]"))?
            .parts();
        let Some((namespace, kind, version, facet)) = protocol::names::versioned(r#type) else {
            return Err(format!(
                "{id:?} is not <type>[/<name>], such as network.Address.v1.configuration/static"
            ));
        };
        let spec = Value::Map(
            name.map(|name| ("name".to_owned(), Value::Scalar(name.to_owned())))
                .into_iter()
                .collect(),
        );
        let text = Document {
            namespace: namespace.to_owned(),
            kind: kind.to_owned(),
            version: version.to_owned(),
            facet: facet.map(str::to_owned),
            name: name.map(str::to_owned),
            spec,
            delete: true,
        }
        .to_string();
        // Read back, so it holds as any document must.
        parse(&text)?
            .pop()
            .ok_or_else(|| format!("{id:?} names no document"))
    }
}

impl Document {
    /// The document a record holds, given its namespace, type, ID and
    /// spec. Returns `None` if the namespace, versioned type, optional
    /// facet, or YAML spec cannot identify a document.
    pub fn from_record(namespace: &str, r#type: &str, spec: &[u8]) -> Option<Document> {
        let (kind, version, facet) = store::configuration::document_name(namespace, r#type)?;
        let text = std::str::from_utf8(spec).ok()?;
        // A spec with nothing set is written as no text at all.
        let spec = yaml::parse(text)
            .ok()?
            .into_iter()
            .next()
            .map_or(Value::Map(Vec::new()), |(_, spec)| spec);
        let name = spec.get("name").and_then(Value::as_str).map(str::to_owned);
        Some(Document {
            namespace: namespace.to_owned(),
            kind: kind.to_owned(),
            version: version.to_owned(),
            facet: facet.map(str::to_owned),
            name,
            spec,
            delete: false,
        })
    }

    /// The spec as the record holds it: YAML.
    pub fn spec_text(&self) -> String {
        yaml::render(&self.spec)
    }
}

pub use store::configuration::{record_api, record_document};

impl fmt::Display for Document {
    /// The document as YAML, which [`parse`] reads back the same.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut api = vec![
            ("namespace".into(), Value::Scalar(self.namespace.clone())),
            ("kind".into(), Value::Scalar(self.kind.clone())),
            ("version".into(), Value::Scalar(self.version.clone())),
        ];
        if let Some(facet) = &self.facet {
            api.push(("facet".into(), Value::Scalar(facet.clone())));
        }
        let api = Value::Map(api);
        let mut fields = vec![("api".into(), api)];
        if self.delete {
            fields.push(("delete".into(), Value::Scalar("true".to_owned())));
        }
        fields.push(("spec".into(), self.spec.clone()));
        let document = Value::Map(fields);
        f.write_str(&yaml::render(&document))
    }
}

/// Reads every document in `text`, or says what's wrong and where.
pub fn parse(text: &str) -> Result<Vec<Document>, String> {
    yaml::parse(text)?
        .into_iter()
        .map(|(line, value)| {
            document(value).map_err(|why| format!("the document at line {line}: {why}"))
        })
        .collect()
}

pub(crate) fn document(value: Value) -> Result<Document, String> {
    let Value::Map(top) = value else {
        return Err("expected `api:` and `spec:`".to_owned());
    };
    if let Some((other, _)) = top
        .iter()
        .find(|(key, _)| !matches!(key.as_str(), "api" | "spec" | "delete"))
    {
        return Err(format!(
            "unknown field `{other}`: a document has only `api`, `spec` and `delete`"
        ));
    }
    let find = |key: &str| top.iter().find(|(k, _)| k == key).map(|(_, v)| v);
    let delete = match find("delete") {
        None => false,
        Some(value) if value.as_str() == Some("true") => true,
        Some(_) => return Err("`delete` is `true`, or left out".to_owned()),
    };

    let api = find("api").ok_or("there is no `api`")?;
    let Value::Map(fields) = api else {
        return Err("`api` holds `namespace`, `kind` and `version`".to_owned());
    };
    if let Some((other, _)) = fields
        .iter()
        .find(|(key, _)| !matches!(key.as_str(), "namespace" | "kind" | "version" | "facet"))
    {
        return Err(format!("unknown field `api.{other}`"));
    }
    let text = |key: &str| -> Result<String, String> {
        api.get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| format!("`api.{key}` is missing"))
    };
    let (namespace, kind, version) = (text("namespace")?, text("kind")?, text("version")?);
    if !protocol::names::is_namespace(&namespace)
        || !kind.starts_with(|c: char| c.is_ascii_uppercase())
        || !kind.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return Err(format!(
            "a document names a namespace and a kind, such as network.Link: {namespace}.{kind}"
        ));
    }
    if !version
        .strip_prefix('v')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(format!("`api.version: {version}` is not v<N>, such as v1"));
    }
    let facet = match api.get("facet") {
        None => None,
        Some(facet) => Some(
            facet
                .as_str()
                .filter(|facet| is_facet(facet))
                .ok_or(
                    "`api.facet` is one lowercase word, such as reflex, and not state or schema",
                )?
                .to_owned(),
        ),
    };

    // `spec:` with nothing set is unset, the same as a spec with no
    // fields: a kind's required fields are its schema's to ask for.
    let spec = find("spec").cloned().unwrap_or(Value::Map(Vec::new()));
    let name = store::configuration::setting_name(&spec)?;

    if delete
        && let Value::Map(fields) = &spec
        && fields.iter().any(|(key, _)| key != "name")
    {
        return Err("a document that deletes holds only its `spec.name`".to_owned());
    }
    Ok(Document {
        namespace,
        kind,
        version,
        facet,
        name,
        spec,
        delete,
    })
}
