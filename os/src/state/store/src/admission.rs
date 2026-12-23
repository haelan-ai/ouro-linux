// SPDX-License-Identifier: MPL-2.0

//! Schema admission happens under the same lock as the writer claim.
//! The Foundation supplies the definitions. A reference to one never
//! assigns a writer. Only a successful claim can produce an Admitted value.
use super::{Collection, Error, Key, Phase, Read, Result, State, Store, Writer, published::Schema};
use protocol::foundation::{Catalog, Category, Entry, TermKey, Vocabulary, standard};
use yaml::Value;

#[cfg(test)]
mod comparison;
mod contract;
#[cfg(test)]
mod tests;

/// Bootstrap is the release's checked snapshot. The second catalog also
/// pins accepted contributions so a restart cannot rebind an old version.
/// A pin alone never makes a withdrawn contribution available.
pub(super) struct Library {
    bootstrap: Vocabulary,
    // Only the release supplies the binding between a program's collection
    // and its semantic facet. The claim operation supplies behavior.
    facets: std::collections::BTreeMap<Collection, TermKey>,
    admitted: Vocabulary,
}

impl Library {
    fn new(bootstrap: &Vocabulary) -> Self {
        Self {
            bootstrap: bootstrap.clone(),
            facets: Default::default(),
            admitted: bootstrap.clone(),
        }
    }
}

impl Default for Library {
    fn default() -> Self {
        Self::new(
            standard::catalog()
                .vocabulary()
                .expect("checked standard library"),
        )
    }
}

impl Store {
    /// The platform supplies its checked vocabulary before serving any
    /// connection. No records, publications or writer grants are created.
    pub fn with_bootstrap(
        types: impl IntoIterator<Item = Collection>,
        catalog: &'static Catalog,
    ) -> Self {
        Self::from_vocabulary(
            types,
            [],
            catalog
                .vocabulary()
                .expect("an admitted bootstrap vocabulary"),
        )
        .expect("no release bindings")
    }

    /// Start with a sealed snapshot. There is no store operation for
    /// replacing it with declarations received from a later writer.
    pub fn from_vocabulary(
        types: impl IntoIterator<Item = Collection>,
        declarations: impl IntoIterator<Item = Collection>,
        vocabulary: &Vocabulary,
    ) -> Result<Self> {
        let mut library = Library::new(vocabulary);
        let mut seen = std::collections::BTreeSet::new();
        for declared in declarations {
            if !declared.matches_namespace() {
                return Err(Error::Denied(format!("{declared}: different namespace")));
            }
            if !crate::names::is_type(&declared.r#type) || !seen.insert(declared.clone()) {
                return Err(Error::Denied(format!(
                    "{declared}: invalid or duplicate release binding"
                )));
            }
            // A declaration without a facet makes no semantic assertion.
            // It still needs the operation's ordinary schema and writer checks.
            if let Some(facet) = crate::names::facet(&declared.r#type) {
                let (key, behavior) = standard::facet(facet)
                    .ok_or_else(|| Error::Denied(format!("{declared}: unknown release facet")))?;
                let key = TermKey::from(key);
                if vocabulary.get(&key).map(|term| &term.category)
                    != Some(&Category::Facet(behavior))
                {
                    return Err(Error::Denied(format!(
                        "{declared}: no such facet in this release"
                    )));
                }
                library.facets.insert(declared, key);
            }
        }
        Ok(Self {
            prerequisites: types.into_iter().collect(),
            state: std::sync::Mutex::new(State {
                library,
                ..State::default()
            }),
            ..Self::default()
        })
    }
}

// A definition address and the declaration of a library must agree.
// A similarly spelled row in an ordinary collection confers no role.
pub(super) fn definition_collection(c: &Collection) -> bool {
    matches!(crate::names::versioned(&c.r#type),
        Some((ns, "Definition", "v1", Some("definition"))) if ns == c.namespace())
}

fn decoded(key: TermKey, spec: &[u8]) -> Option<Entry> {
    let fields = Read::declaration(spec)?;
    let text = |key| fields.get(key)?.as_str();
    let behavior = match fields.get("behavior") {
        None => None,
        Some(v) => Some(v.as_str().filter(|value| !value.is_empty())?),
    };
    let uses = match fields.get("uses") {
        None => Vec::new(),
        Some(Value::List(items)) => items
            .iter()
            .map(|v| v.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?,
        _ => return None,
    };
    if text("source")?.trim().is_empty() {
        return None;
    }
    let mut entry = Entry::new(
        key,
        Category::parse(text("category")?, behavior.unwrap_or(""))?,
        text("description")?,
    );
    for reference in uses {
        if !entry.uses.insert(TermKey::parse(&reference)?) {
            return None;
        }
    }
    Some(entry)
}

/// A writer can bind contributions only through its current read grants.
/// In-process callers are the store itself, as with ordinary record reads.
#[derive(Clone, Copy)]
pub(super) struct Applicant<'a> {
    pub(super) writer: Writer,
    pub(super) reads: &'a dyn Fn(&State, &str, &str) -> bool,
}

impl From<Writer> for Applicant<'_> {
    fn from(writer: Writer) -> Self {
        Self {
            writer,
            reads: &|_, _, _| true,
        }
    }
}

struct Resolved {
    namespace: String,
    checked: protocol::foundation::contract::Resolved,
    schema: Schema,
}

/// Only this module can advance the batch from resolved to admitted.
/// Each schema stays paired with the exact collection the writer claimed.
pub(super) struct Admitted(Resolved);

impl Admitted {
    pub(super) fn into_parts(self) -> (Collection, Schema) {
        // A checked layout cannot be republished against a different type.
        let Resolved {
            namespace,
            checked,
            schema,
        } = self.0;
        (
            Collection::new(&namespace, &checked.record().address.id),
            schema,
        )
    }
}

impl State {
    fn available(&self, applicant: Applicant<'_>, key: &TermKey) -> bool {
        self.library
            .admitted
            .available(key, |reference| self.readable_term(applicant, reference))
    }

    fn readable_term(&self, applicant: Applicant<'_>, reference: &TermKey) -> bool {
        if self.library.bootstrap.get(reference).is_some() {
            return true;
        }
        let address = reference.address();
        let key = Key::new(&reference.namespace, &address.type_name, &address.id);
        (applicant.reads)(self, key.namespace(), &key.r#type)
            && self
                .records
                .get(&key)
                .is_some_and(|row| row.phase == Phase::Active)
            && self
                .published
                .schema(&key.collection())
                .is_some_and(Schema::library)
    }

    /// Called after the writer and record shape checks, before insertion.
    /// Only identical projections of previously admitted entries can recur.
    pub(super) fn definition(
        &self,
        applicant: Applicant<'_>,
        key: &Key,
        spec: &[u8],
    ) -> Result<Option<Vocabulary>> {
        if !self
            .published
            .schema(&key.collection())
            .is_some_and(Schema::library)
        {
            return Ok(None);
        }
        let invalid = || Error::Denied(format!("{key}: invalid or unavailable definition"));
        let address = key.address().ok_or_else(invalid)?;
        let reference = TermKey::parse(&address.to_string()).ok_or_else(invalid)?;
        let entry = decoded(reference.clone(), spec).ok_or_else(invalid)?;
        if entry.uses.iter().any(|k| !self.available(applicant, k)) {
            return Err(invalid());
        }
        if let Some(old) = self.library.admitted.get(&reference) {
            return if old == &entry {
                Ok(None)
            } else {
                Err(Error::Denied(format!(
                    "{key}: a changed definition needs a new version"
                )))
            };
        }
        let granted = self.claims.get(&key.collection()) == Some(&applicant.writer);
        self.library
            .admitted
            .extend(&[entry], |key| granted && key == &reference)
            .map(Some)
            .ok_or_else(invalid)
    }

    // Holding the store lock keeps the checked vocabulary current until
    // the Engine accepts the record that publishes this definition.
    pub(super) fn install_definition(&mut self, vocabulary: Vocabulary) {
        self.library.admitted = vocabulary;
    }

    fn resolve(
        &self,
        applicant: Applicant<'_>,
        collection: &Collection,
        schema: Schema,
    ) -> Result<Resolved> {
        // A writer leaving does not convert a retained setting into a
        // report. Keep the class until the claim and its last record retire.
        if !protocol::enforcement::retains(
            self.claims.contains_key(collection)
                || self.persisted.contains(collection)
                || self.records.keys().any(|key| key.is_in(collection)),
            self.published.schema(collection).map(Schema::kind),
            schema.kind(),
        ) {
            return Err(Error::Denied(format!(
                "{collection}: a live collection must keep its class"
            )));
        }
        if definition_collection(collection) != schema.library() {
            return Err(Error::Denied(format!(
                "{collection}: only a declared library publishes definitions"
            )));
        }
        if schema.library() && !schema.describes_library() {
            return Err(Error::Denied(format!(
                "{collection}: a library must describe its definitions and their links"
            )));
        }
        let proposed = schema.contract(collection, self.library.facets.get(collection).cloned())?;
        let checked = self
            .library
            .admitted
            .resolve(proposed, |key| self.readable_term(applicant, key))
            .map_err(|reason| {
                Error::Denied(format!(
                    "{collection}: invalid or unavailable schema binding ({reason:?})"
                ))
            })?;
        Ok(Resolved {
            namespace: collection.namespace().to_owned(),
            checked,
            schema,
        })
    }

    pub(super) fn admit(
        &mut self,
        applicant: Applicant<'_>,
        collections: &[Collection],
        schemas: Vec<Schema>,
    ) -> Result<Vec<Admitted>> {
        assert_eq!(collections.len(), schemas.len());
        // Reject a conflicting claim before resolving any of the proposed
        // bindings. No claim changes until every schema is ready.
        self.can_take(applicant.writer, collections)?;
        let mut resolved = Vec::with_capacity(schemas.len());
        for (collection, schema) in collections.iter().zip(schemas) {
            let checked = self.resolve(applicant, collection, schema);
            resolved.push(self.gated(
                collection.namespace(),
                &[format!("{collection}/*")],
                checked,
            )?);
        }
        self.take(applicant.writer, collections)?;
        Ok(resolved.into_iter().map(Admitted).collect())
    }
}
