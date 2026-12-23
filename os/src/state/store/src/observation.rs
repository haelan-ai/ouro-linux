// SPDX-License-Identifier: MPL-2.0

//! A reference selects an address. Its registered writer describes what
//! can be observed there. The caller still needs permission to read it.

use super::{Collection, Error, Key, Read, Record, Result, State, Store, published};

/// For mirrors of the store's published schemas. An absent schema never
/// authorizes a read, even while an older value is still visible.
pub fn input(schema: &[u8]) -> bool {
    Read::declaration(schema).is_some_and(|fields| {
        fields.get("class").and_then(yaml::Value::as_str) == Some("state")
            && fields.get("lifetime").is_none()
            && fields.get("reference").is_none()
    })
}

/// A configuration's observation can have a different kind, version and
/// ID. Its name identifies a collection, never an additional read grant.
pub fn target<'a>(source: &str, schema: &'a yaml::Value) -> Option<&'a str> {
    if schema.get("class")?.as_str()? != "intent" || schema.get("lifetime").is_some() {
        return None;
    }
    let ty = schema.get("observed-by")?.as_str()?;
    valid_target(source, ty).then_some(ty)
}

pub(super) fn valid_target(source: &str, ty: &str) -> bool {
    crate::names::is_type(source)
        && crate::names::is_type(ty)
        && ty != source
        && crate::names::namespace(ty) == crate::names::namespace(source)
        && crate::names::split(ty).1 != crate::names::CONDITIONS
}

impl State {
    pub(super) fn observer_of(&self, target: &Collection) -> Option<&Collection> {
        self.intents.keys().find(|kind| {
            kind.namespace() == target.namespace()
                && self
                    .published
                    .schema(kind)
                    .and_then(published::Schema::observed_by)
                    == Some(target.r#type.as_str())
        })
    }

    fn observes(&self, collection: &Collection) -> bool {
        self.claims.contains_key(collection)
            && !self.secrets.contains(collection)
            && !self.intents.contains_key(collection)
            && self
                .published
                .schema(collection)
                .is_some_and(published::Schema::input)
    }
}

impl Store {
    /// Bind install checks once, from the same declarations as the writers.
    pub fn with_prerequisites(types: impl IntoIterator<Item = Collection>) -> Self {
        Self {
            prerequisites: types.into_iter().collect(),
            ..Self::default()
        }
    }

    pub fn prerequisites(&self) -> impl Iterator<Item = &Collection> {
        self.prerequisites.iter()
    }

    pub(super) fn check_prerequisites(
        &self,
        types: &[Collection],
        schema: Option<&published::Schema>,
    ) -> Result<()> {
        if types.iter().any(|t| self.prerequisites.contains(t))
            && !schema.is_some_and(|s| s.holds("holds") && s.holds("needed"))
        {
            return self.gate(
                types,
                Err(Error::Denied(
                    "an installation prerequisite must publish observed holds and needed fields"
                        .into(),
                )),
            );
        }
        Ok(())
    }

    pub fn observes(&self, collection: &Collection) -> bool {
        self.state().observes(collection)
    }

    /// Recheck the class and apply field masks in the same snapshot.
    pub fn observation(&self, key: &Key) -> Option<Record> {
        let mut state = self.state();
        if !state.observes(&key.collection()) {
            return None;
        }
        let record = state.records.get(key)?.clone();
        Some(self.masks(&mut state).mask(record))
    }
}
