// SPDX-License-Identifier: MPL-2.0

//! Textual record identity. A collection uses an explicit wildcard.
//! A condition has no type. Neither can masquerade as a record.

use super::{DEFAULT_ID, ScopedAddress, names};
use std::fmt;

/// The only spelling emitted for one record, borrowed from caller input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordName<'a> {
    ty: &'a str,
    id: &'a str,
}

impl<'a> RecordName<'a> {
    /// A field and a wildcard are selectors outside the instance ID.
    pub fn new(ty: &'a str, id: &'a str) -> Option<Self> {
        (names::is_record_type(ty)
            && !id.is_empty()
            && id != "*"
            && !id.contains('#')
            && !id.contains(char::is_whitespace)
            && (!ty.ends_with(".schema") || id == DEFAULT_ID))
            .then_some(Self { ty, id })
    }

    /// Split once after the type. The remainder is one instance ID,
    /// including any prefix length. The unnamed instance has no slash.
    pub fn parse(text: &'a str) -> Option<Self> {
        match text.split_once('/') {
            None => Self::new(text, DEFAULT_ID),
            Some((_, DEFAULT_ID)) => None,
            Some((ty, id)) => Self::new(ty, id),
        }
    }

    /// The exact namespace, type and internal storage ID.
    pub fn parts(self) -> (&'a str, &'a str, &'a str) {
        (names::namespace(self.ty), self.ty, self.id)
    }

    /// The same identity for an indexed lookup.
    pub fn key(self) -> ScopedAddress {
        ScopedAddress::of(self.ty, self.id)
    }
}

pub(super) fn write_name(f: &mut fmt::Formatter<'_>, ty: &str, id: &str) -> fmt::Result {
    f.write_str(ty)?;
    if id != DEFAULT_ID {
        write!(f, "/{id}")?;
    }
    Ok(())
}

impl fmt::Display for RecordName<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_name(f, self.ty, self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_spelling_for_each_instance_preserves_nested_scope_and_ids() {
        for ty in ["lab.east.Gauge.v1.state", "lab.east.Gauge.v1.state.series"] {
            for id in [DEFAULT_ID, "north", "default:1.2.3.4", "a/b/c"] {
                let key = ScopedAddress::of(ty, id);
                let expected = if id == DEFAULT_ID {
                    ty.to_owned()
                } else {
                    format!("{ty}/{id}")
                };
                assert_eq!(key.to_string(), expected);
                let name = RecordName::parse(&expected).unwrap();
                assert_eq!(name.key(), key);
                assert_eq!(name.to_string(), expected);
                assert!(RecordName::parse(&format!("lab.east/{ty}/{id}")).is_none());
                assert!(RecordName::parse(&format!("{ty}/default")).is_none());
                let wrong = ScopedAddress::new("lab", ty, id);
                assert_ne!(wrong, key);
                assert_eq!(wrong.address(), None);
                assert!(RecordName::parse(&wrong.to_string()).is_none());
            }
        }
        for invalid in [
            "lab/east",
            "lab.east.Gauge.v1.state/",
            "lab.Gauge.v01.state",
            "lab.Gauge.v1.state/*",
            "lab.Gauge.v1.state#x",
            "lab.Gauge.v1.state.schema/extra",
        ] {
            assert!(RecordName::parse(invalid).is_none(), "{invalid}");
        }
    }
}
