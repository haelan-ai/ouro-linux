// SPDX-License-Identifier: MPL-2.0

//! Sensitive fields: values that are written and never shown, such as a
//! Wi-Fi key or a token. A type's schema marks each with `sensitive: true`
//! (`config::schema::Shape::Sensitive`). The store keeps the real bytes, so
//! signatures, the history and its owner's reads still work, and every read
//! it serves gives [`MASK`] in their place: the same for every value, empty
//! or long, so a reader learns neither the value nor its length. Only the
//! type's owner reads the real value, by an explicit call
//! (`Client::get_sensitive`), to apply it.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    Key, Record,
    configuration::{Bindings, CURRENT, Role},
};

/// What every read gives in place of a sensitive value.
pub const MASK: &str = "••••••";

/// The sensitive fields' names, by type, from the schemas the store holds.
#[derive(Clone, Debug, Default)]
pub struct Sensitive {
    configuration: Bindings,
    /// By namespace and type.
    by_type: BTreeMap<(String, String), BTreeSet<String>>,
    /// Every type's: for the records that carry other types' documents,
    /// such as proposals, applies and the history.
    all: BTreeSet<String>,
}

impl Sensitive {
    /// From every record: those that are a type's schema,
    /// `<type>.schema/default`, say its sensitive fields.
    pub fn from_records<'a>(records: impl Iterator<Item = &'a Record>) -> Self {
        Self::using(CURRENT, records)
    }

    pub fn using<'a>(configuration: Bindings, records: impl Iterator<Item = &'a Record>) -> Self {
        let mut sensitive = Self {
            configuration,
            ..Self::default()
        };
        for record in records {
            let Some(r#type) = record.key.r#type.strip_suffix(".schema") else {
                continue;
            };
            if record.key.id != "default" {
                continue;
            }
            let found = names(&String::from_utf8_lossy(&record.spec));
            if found.is_empty() {
                continue;
            }
            sensitive.all.extend(found.iter().cloned());
            sensitive
                .by_type
                .insert((record.key.namespace.clone(), r#type.to_owned()), found);
        }
        sensitive
    }

    /// The sensitive fields of `namespace`'s `type`, if it has any.
    pub fn of(&self, namespace: &str, r#type: &str) -> Option<&BTreeSet<String>> {
        self.by_type.get(&(namespace.to_owned(), r#type.to_owned()))
    }

    /// Whether any type has a sensitive field.
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// The names masked in `key`'s record: its type's own, or, for a record
    /// that carries other types' documents, every type's.
    fn names_for(&self, key: &Key) -> Option<&BTreeSet<String>> {
        if carries_documents(self.configuration, key) {
            return (!self.all.is_empty()).then_some(&self.all);
        }
        self.by_type
            .get(&(key.namespace.clone(), key.r#type.clone()))
    }

    /// `record` as a reader sees it: each sensitive value [`MASK`]. An
    /// apply that held one also hides its signature, which, with the rest
    /// of the documents in view, would let a reader test guesses.
    pub fn mask(&self, mut record: Record) -> Record {
        // Historical objects can outlive their writer and its schema.
        // Process the stored protection markers before the live rules.
        if record.key.namespace == "history"
            && record
                .spec
                .windows(SALT.len())
                .any(|w| w == SALT.as_bytes())
            && let Ok(spec) = std::str::from_utf8(&record.spec)
            && let Some(masked) = mask_saved(spec)
        {
            record.spec = masked.into_bytes();
        }
        let Some(names) = self.names_for(&record.key) else {
            return record;
        };
        let spec = String::from_utf8_lossy(&record.spec).into_owned();
        // Documents are masked by the type each names; what names none,
        // such as a history blob, by every type's names.
        let (text, masked) = if carries_documents(self.configuration, &record.key) {
            self.mask_documents(&spec, Some(names))
        } else {
            mask_text(&spec, names)
        };
        if masked {
            let text = if self
                .configuration
                .role(&record.key.namespace, &record.key.r#type)
                == Some(Role::Applied)
            {
                hide_signature(&text)
            } else {
                text
            };
            record.spec = text.into_bytes();
        }
        record
    }

    /// `text`, such as the config read back, each document's sensitive
    /// values masked by the type its `api` names, so a plain field that
    /// shares a name with another type's sensitive one reads as it is.
    pub fn mask_all(&self, text: &str) -> String {
        if self.all.is_empty() {
            return text.to_owned();
        }
        self.mask_documents(text, None).0
    }

    /// `text`'s documents, each cut at a `---` or `=== ` line, masked by
    /// the type its `api` names; one that names none by `otherwise`, if
    /// given. Whether anything was masked.
    fn mask_documents(&self, text: &str, otherwise: Option<&BTreeSet<String>>) -> (String, bool) {
        let mut out = String::with_capacity(text.len());
        let mut masked = false;
        let mut part = String::new();
        let flush = |part: &mut String, out: &mut String, masked: &mut bool| {
            let names = match document_type(part) {
                Some(key) => self.by_type.get(&key),
                None => otherwise,
            };
            match names {
                Some(names) => {
                    let (text, any) = mask_text(part, names);
                    *masked |= any;
                    out.push_str(&text);
                }
                None => out.push_str(part),
            }
            part.clear();
        };
        for line in text.split_inclusive('\n') {
            if line.starts_with("---") || line.starts_with("=== ") {
                flush(&mut part, &mut out, &mut masked);
                out.push_str(line);
            } else {
                part.push_str(line);
            }
        }
        flush(&mut part, &mut out, &mut masked);
        (out, masked)
    }
}

/// The namespaces whose owner may read `record`'s sensitive values: its
/// own; for config's proposals and expanded documents, which are another
/// namespace's documents, that namespace's too; and config's and the
/// history's, the config program's, which keeps every apply in its slots
/// and the history, and so reads them all.
pub fn owner(record: &Record) -> Vec<String> {
    owners(CURRENT, record)
}

pub(crate) fn owners(configuration: Bindings, record: &Record) -> Vec<String> {
    let mut owners = vec![
        record.key.namespace.clone(),
        "config".to_owned(),
        "history".to_owned(),
    ];
    if record.key.namespace == "config" {
        let of_document = match configuration.role(&record.key.namespace, &record.key.r#type) {
            // `<namespace>.<kind>.<version>/<name>`.
            Some(Role::Expanded) => Some(crate::names::namespace(&record.key.id).to_owned()),
            // The document itself, its `api` first.
            Some(Role::Proposal) => String::from_utf8_lossy(&record.spec)
                .lines()
                .find_map(|line| line.trim().strip_prefix("namespace: ").map(str::to_owned)),
            _ => None,
        };
        owners.extend(of_document);
    }
    owners
}

/// The intake and the history can hold documents from any namespace.
/// Each judge also receives documents in its own namespace.
fn carries_documents(configuration: Bindings, key: &Key) -> bool {
    key.namespace == "config"
        || key.namespace == "history"
        || matches!(
            configuration.role(&key.namespace, &key.r#type),
            Some(Role::Proposal | Role::Expanded | Role::Accepted)
        )
}

/// The sensitive fields a schema names: each field map with `sensitive:
/// true`, by its `name`, at any depth.
pub fn names(schema: &str) -> BTreeSet<String> {
    // The last `name:` seen at each indentation: a field's keys share one.
    let mut named: BTreeMap<usize, String> = BTreeMap::new();
    let mut found = BTreeSet::new();
    for line in schema.lines() {
        let (indent, key, value) = match split(line) {
            Some(parts) => parts,
            None => continue,
        };
        named.retain(|&at, _| at <= indent);
        match key {
            "name" => {
                named.insert(indent, value.trim().to_owned());
            }
            "sensitive" if value.trim() == "true" => {
                if let Some(name) = named.get(&indent) {
                    found.insert(name.clone());
                }
            }
            _ => {}
        }
    }
    found
}

/// A line's key, its indentation (where the key starts, past any `- `),
/// and its value: `key: value` as YAML writes it, or `key=value` as
/// observed state does.
fn split(line: &str) -> Option<(usize, &str, &str)> {
    let mut rest = line.trim_start_matches(' ');
    let mut indent = line.len() - rest.len();
    while let Some(item) = rest.strip_prefix("- ") {
        rest = item.trim_start_matches(' ');
        indent = line.len() - rest.len();
    }
    let colon = rest
        .find(": ")
        .or_else(|| rest.ends_with(':').then(|| rest.len() - 1));
    let equals = rest.find('=');
    let at = match (colon, equals) {
        (Some(c), Some(e)) => c.min(e),
        (Some(c), None) => c,
        (None, Some(e)) => e,
        (None, None) => return None,
    };
    let key = &rest[..at];
    if key.is_empty() || key.contains(' ') {
        return None;
    }
    let value = rest[at..]
        .strip_prefix(": ")
        .or_else(|| rest[at..].strip_prefix(':'))
        .or_else(|| rest[at..].strip_prefix('='))
        .unwrap_or_default();
    Some((indent, key, value))
}

/// The history writer stores each protected field beside its own
/// generated marker. Mask just that pair. A different document or
/// another occurrence of the same field can have different rules.
fn mask_saved(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut lines = text.split_inclusive('\n').peekable();
    let mut masked = false;
    while let Some(line) = lines.next() {
        let body = line.strip_suffix('\n').unwrap_or(line);
        if let Some((indent, name, _)) = split(body)
            && let Some((at, key, value)) = lines
                .peek()
                .and_then(|next| split(next.trim_end_matches('\n')))
            && at == indent
            && key.strip_suffix(SALT) == Some(name)
            && value.len() == 32
            && value.bytes().all(|b| b.is_ascii_hexdigit())
        {
            out.push_str(&mask_text(line, &[name.to_owned()].into()).0);
            lines.next();
            masked = true;
        } else {
            out.push_str(line);
        }
    }
    masked.then_some(out)
}

/// The salt a sensitive value is kept with in the history, `<name>-salt`.
const SALT: &str = "-salt";

/// Whether `key` is the salt line of a field in `names`.
fn is_salt(key: &str, names: &BTreeSet<String>) -> bool {
    key.strip_suffix(SALT)
        .is_some_and(|name| names.contains(name))
}

/// `text` as the history keeps it: each sensitive value followed by a line
/// `<name>-salt: <random hex>`, so the hash of what holds it, which the
/// history publishes, can't be used to test guesses at the value, the
/// other fields being in view. `previous`, what the history kept for the
/// same thing last, is kept as it is when its values haven't changed, so
/// the same config hashes the same, boot after boot.
pub fn salt(text: &str, names: &BTreeSet<String>, previous: Option<&str>) -> String {
    if let Some(previous) = previous
        && unsalt(previous, names) == text
        && (previous != text
            || !text
                .lines()
                .any(|line| split(line).is_some_and(|(_, key, _)| names.contains(key))))
    {
        return previous.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        out.push_str(line);
        let body = line.strip_suffix('\n').unwrap_or(line);
        if let Some((indent, key, _)) = split(body)
            && names.contains(key)
        {
            if !line.ends_with('\n') {
                out.push('\n');
            }
            let separator = if body[indent..].starts_with(&format!("{key}=")) {
                "="
            } else {
                ": "
            };
            out.push_str(&format!(
                "{}{key}{SALT}{separator}{}\n",
                " ".repeat(indent),
                random_hex()
            ));
        }
    }
    out
}

/// `text` without the salts [`salt`] added.
pub fn unsalt(text: &str, names: &BTreeSet<String>) -> String {
    text.split_inclusive('\n')
        .filter(|line| {
            let body = line.strip_suffix('\n').unwrap_or(line);
            !split(body).is_some_and(|(_, key, _)| is_salt(key, names))
        })
        .collect()
}

/// `text` without any salt [`salt`] added, knowing no schema: each line
/// `<name>-salt` right after a line of `<name>`, as at boot, before the
/// plugins have said which fields are sensitive.
pub fn unsalt_any(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last: Option<String> = None;
    for line in text.split_inclusive('\n') {
        let body = line.strip_suffix('\n').unwrap_or(line);
        let key = split(body).map(|(_, key, _)| key.to_owned());
        let salt = key.as_deref().and_then(|key| key.strip_suffix(SALT));
        if salt.is_some() && salt == last.as_deref() {
            last = None;
            continue;
        }
        out.push_str(line);
        last = key;
    }
    out
}

/// 16 random bytes, as hex: the kernel's.
fn random_hex() -> String {
    let mut bytes = [0u8; 16];
    let read = std::fs::File::open("/dev/urandom")
        .and_then(|mut random| std::io::Read::read_exact(&mut random, &mut bytes));
    // Without randomness a salt protects nothing; never keep one that
    // pretends to.
    read.expect("reading /dev/urandom for a salt");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `text` with each value of a field in `names` replaced by [`MASK`], and
/// its salt, if the history added one, left out; and whether any was.
pub fn mask_text(text: &str, names: &BTreeSet<String>) -> (String, bool) {
    let mut masked = false;
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let body = line.strip_suffix('\n').unwrap_or(line);
        match split(body) {
            Some((_, key, _)) if is_salt(key, names) => masked = true,
            Some((_, key, value)) if names.contains(key) => {
                masked = true;
                let head = &body[..body.len() - value.len()];
                let head = if value.is_empty() && head.ends_with(':') {
                    format!("{head} ")
                } else {
                    head.to_owned()
                };
                out.push_str(&head);
                out.push_str(MASK);
                if line.ends_with('\n') {
                    out.push('\n');
                }
            }
            _ => out.push_str(line),
        }
    }
    (out, masked)
}

/// Read only the header written by config. A field in the spec can
/// have the same name as a header field, including `facet`.
fn document_type(document: &str) -> Option<(String, String)> {
    let mut lines = document.lines();
    lines.find(|line| *line == "api:")?;
    let header = lines.take_while(|line| line.starts_with("  "));
    let field = |name: &str| {
        header
            .clone()
            .find_map(|line| line.strip_prefix(&format!("  {name}: ")))
            .map(str::trim)
    };
    let (namespace, kind, version) = (field("namespace")?, field("kind")?, field("version")?);
    Some((
        namespace.to_owned(),
        crate::configuration::document_type(namespace, kind, version, field("facet")),
    ))
}

/// An apply's record with its `signature=` hidden.
fn hide_signature(text: &str) -> String {
    text.split_inclusive('\n')
        .map(|line| {
            if line.starts_with("signature: ") {
                format!("signature: {MASK}\n")
            } else {
                line.to_owned()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = "class: intent\ntype: map\nfields:\n  - name: ssid\n    type: text\n    required: true\n  - name: networks\n    type: list\n    items:\n      type: map\n      fields:\n        - name: psk\n          type: text\n          sensitive: true\n          required: false\n  - name: token\n    type: text\n    sensitive: true\n";

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn a_schema_names_its_sensitive_fields_at_any_depth() {
        assert_eq!(names(SCHEMA), set(&["psk", "token"]));
        assert!(
            names("class: state\ntype: map\nfields:\n  - name: up\n    type: bool\n").is_empty()
        );
    }

    #[test]
    fn every_value_masks_the_same_whatever_its_length() {
        let names = set(&["psk", "token"]);
        let spec = "ssid: home\nnetworks:\n  - psk: correct horse battery staple\n  - psk: x\ntoken:\nother: kept\n";
        let (masked, any) = mask_text(spec, &names);
        assert!(any);
        assert_eq!(
            masked,
            format!(
                "ssid: home\nnetworks:\n  - psk: {MASK}\n  - psk: {MASK}\ntoken: {MASK}\nother: kept\n"
            )
        );
        let (state, _) = mask_text("token: abc\nup: true\n", &names);
        assert_eq!(state, format!("token: {MASK}\nup: true\n"));
    }

    #[test]
    fn a_salt_is_kept_while_its_value_is_and_never_shown() {
        let names = set(&["psk"]);
        let spec = "ssid: home\nnetworks:\n  - psk: hunter2\n";
        let salted = salt(spec, &names, None);
        assert!(
            salted.contains("  - psk: hunter2\n    psk-salt: "),
            "{salted}"
        );
        assert_eq!(unsalt(&salted, &names), spec);
        // The same value again: the same salt, so the same hash.
        assert_eq!(salt(spec, &names, Some(&salted)), salted);
        // Another value: a new salt.
        let changed = "ssid: home\nnetworks:\n  - psk: hunter3\n";
        let resalted = salt(changed, &names, Some(&salted));
        assert_ne!(unsalt(&resalted, &names), unsalt(&salted, &names));
        // Two salts of one value differ: guesses can't be precomputed.
        assert_ne!(salt(spec, &names, None), salted);
        // A reader sees neither the value nor its salt.
        let (shown, _) = mask_text(&salted, &names);
        assert_eq!(shown, format!("ssid: home\nnetworks:\n  - psk: {MASK}\n"));
    }

    #[test]
    fn document_masking_and_owner_lookup_follow_the_bound_roles() {
        let config = CURRENT
            .with(&[
                (Role::Accepted, "Last.v2"),
                (Role::Applied, "config.Journal.v3"),
                (Role::Proposal, "Draft.v2"),
                (Role::Expanded, "Resolved.v2"),
            ])
            .unwrap();
        let schema = Record {
            key: Key::new("wifi", "wifi.Network.v1.schema", "default"),
            version: 1,
            spec: SCHEMA.as_bytes().to_vec(),
            phase: crate::Phase::Active,
            finalizers: Vec::new(),
        };
        let guard = Sensitive::using(config, [&schema].into_iter());
        let sample = b"signature: SAMPLE_SIGNATURE\n---\napi:\n  namespace: wifi\n  kind: Network\n  version: v1\nspec:\n  token: SAMPLE_FIELD\n";
        let record = |ns, ty| Record {
            key: Key::new(ns, ty, "wifi.Network.v1/home"),
            spec: sample.to_vec(),
            ..schema.clone()
        };
        for (ns, ty) in [
            ("config", "config.Journal.v3"),
            ("wifi", "wifi.Last.v2"),
            ("wifi", "wifi.Draft.v2"),
            ("wifi", "wifi.Resolved.v2"),
        ] {
            let shown = String::from_utf8(guard.mask(record(ns, ty)).spec).unwrap();
            assert!(!shown.contains("SAMPLE_FIELD"));
            if ns == "config" {
                assert!(!shown.contains("SAMPLE_SIGNATURE"));
            }
        }
        for ty in ["config.Draft.v2", "config.Resolved.v2"] {
            assert!(
                owners(config, &record("config", ty))
                    .iter()
                    .any(|ns| ns == "wifi")
            );
        }
        for ty in ["config.Proposal.v1", "config.Expanded.v1"] {
            assert!(
                !owners(config, &record("config", ty))
                    .iter()
                    .any(|ns| ns == "wifi")
            );
        }
    }

    #[test]
    fn an_apply_holding_a_secret_hides_its_signature() {
        let schema = Record {
            key: Key::new("wifi", "wifi.Network.v1.schema", "default"),
            version: 1,
            spec: SCHEMA.as_bytes().to_vec(),
            phase: crate::Phase::Active,
            finalizers: Vec::new(),
        };
        let sensitive = Sensitive::from_records([&schema].into_iter());
        let applied = Record {
            key: Key::new("config", crate::configuration::APPLIED, "7"),
            spec: b"signer: admin\nsignature: 3045abcd\napplied: |\n  spec:\n    token: hunter2\n"
                .to_vec(),
            ..schema.clone()
        };
        let shown = String::from_utf8(sensitive.mask(applied).spec).unwrap();
        assert!(
            !shown.contains("hunter2") && !shown.contains("3045abcd"),
            "{shown}"
        );
        // A type's own records: only its own names.
        let other = Record {
            key: Key::new("time", "time.Sync.v1.configuration", "default"),
            spec: b"token: not-a-secret-here\n".to_vec(),
            ..schema
        };
        assert_eq!(sensitive.mask(other.clone()).spec, other.spec);
    }
}

#[cfg(test)]
#[test]
fn a_saved_marker_is_local_to_its_value_even_when_the_schema_is_gone() {
    let raw = "dose: private\n";
    let names = ["dose".to_owned()].into();
    let saved = salt(raw, &names, Some(raw));
    let joined = format!("blob\n{saved}---\ndose: public\nx-salt: arbitrary\n");
    assert_eq!(
        mask_saved(&joined),
        Some(format!(
            "blob\ndose: {MASK}\n---\ndose: public\nx-salt: arbitrary\n"
        ))
    );
    assert_eq!(mask_saved("dose: public\ndose-salt: sample\n"), None);
    assert_eq!(salt(raw, &names, Some(&saved)), saved);
}
