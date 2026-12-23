// SPDX-License-Identifier: MPL-2.0

//! A document identifies a record by type and an optional name.

use super::{ScopedAddress, names};
use std::fmt;

/// The record selected by a document that omits its name.
pub const DEFAULT_ID: &str = "default";

/// A named document and an unnamed one have distinct addresses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DocumentId<'a> {
    /// The type includes the full namespace.
    ty: &'a str,
    /// The spelling supplied by the writer.
    name: Option<&'a str>,
}

impl<'a> DocumentId<'a> {
    /// Read a document ID. Only the owner's declaration can make it a setting.
    pub fn parse(text: &'a str) -> Option<Self> {
        let (ty, name) = match text.split_once('/') {
            Some((ty, name)) if Self::valid_name(name) => (ty, Some(name)),
            Some(_) => return None,
            None => (text, None),
        };
        names::is_type(ty).then_some(Self { ty, name })
    }

    /// The complete type and the optional name, as validated at intake.
    pub fn parts(self) -> (&'a str, Option<&'a str>) {
        (self.ty, self.name)
    }

    /// An ID must survive a round trip through history. Resolving an
    /// expression may change a field, but cannot choose the record to edit.
    pub fn valid_name(name: &str) -> bool {
        !name.is_empty()
            && name != DEFAULT_ID
            && name != "*"
            && !name.contains(['/', '#'])
            && !name.contains(char::is_whitespace)
            && !name.contains("${")
    }

    /// Only an unnamed document can occupy the unnamed slot.
    pub fn record_id(name: Option<&'a str>) -> &'a str {
        name.unwrap_or(DEFAULT_ID)
    }

    /// Use the same key when writing, following a link and looking up history.
    pub fn key(self) -> ScopedAddress {
        ScopedAddress::of(self.ty, Self::record_id(self.name))
    }
}

impl fmt::Display for DocumentId<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.ty)?;
        if let Some(name) = self.name {
            write!(f, "/{name}")?;
        }
        Ok(())
    }
}
