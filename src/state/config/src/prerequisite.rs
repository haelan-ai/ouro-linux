// SPDX-License-Identifier: MPL-2.0

//! Prerequisites: what each system needs from the machine before a node
//! is installed on it, each its owner's record,
//! `<namespace>/<namespace>.Prerequisite.v1.condition/<name>`, published every
//! boot: `holds`, `needed` (`yes` refuses an install while it doesn't hold;
//! `no` warns), `description` (what's needed, in a line), `why` (while it
//! doesn't hold, or a warning while it does), then `source=`. Nothing about
//! any one system is written into the installer: it reads every namespace's.

use crate::schema::{Described, Mark, Nature, Observed, Shape};

/// Exact bindings from a store snapshot. Only the store can mark a
/// schema as an installation prerequisite, using the signed declaration.
pub fn collections<'a>(
    records: impl IntoIterator<Item = &'a store::Record>,
) -> std::collections::BTreeSet<store::Collection> {
    records
        .into_iter()
        .filter_map(|record| {
            let ty = record.key.r#type.strip_suffix(".schema")?;
            let read = store::Read::of(&record.spec);
            (record.key.id == "default"
                && read.get("class") == Some("state")
                && read.get("prerequisite") == Some("yes")
                && store::names::namespace(ty) == record.key.namespace)
                .then(|| store::Collection::new(&record.key.namespace, ty))
        })
        .collect()
}

/// The type of `namespace`'s prerequisites.
pub fn r#type(namespace: &str) -> String {
    format!("{namespace}.Prerequisite.v1.condition")
}

/// A prerequisite's fields, for its type's published schema.
/// What of a prerequisite an anonymized export may carry: whether it
/// holds and whether it's needed; not its words.
pub const MARKS: &[(&str, Mark, &str)] = &[
    ("holds", Mark::Shareable, "yes"),
    ("needed", Mark::Shareable, "yes"),
];

pub const FIELDS: &[Observed] = &[
    Observed {
        name: "holds",
        shape: Shape::Bool,
        nature: Nature::Fact,
        description: "whether the machine has it",
    },
    Observed {
        name: "needed",
        shape: Shape::Choice(&["yes", "no"]),
        nature: Nature::Fact,
        description: "yes: an install is refused while it doesn't hold; no: a warning",
    },
    Observed {
        name: "description",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "what's needed, in a line",
    },
    Observed {
        name: "why",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "why it doesn't hold, or what to know while it does",
    },
];

/// A prerequisite, described, in whichever namespace keeps it.
pub const DESCRIBED: Described = Described::new(
    "<namespace>.Prerequisite.v1.condition",
    "something a system needs from the machine before a node is installed on it, and whether it holds",
    FIELDS,
);

/// One prerequisite as its record's spec.
pub fn spec(
    holds: bool,
    needed: bool,
    description: &str,
    why: Option<&str>,
    source: &str,
) -> store::Written {
    let mut lines = vec![
        (crate::field!(DESCRIBED, "holds"), holds.to_string()),
        (
            crate::field!(DESCRIBED, "needed"),
            if needed { "yes" } else { "no" }.to_owned(),
        ),
        (
            crate::field!(DESCRIBED, "description"),
            description.to_owned(),
        ),
    ];
    if let Some(why) = why {
        lines.push((crate::field!(DESCRIBED, "why"), why.to_owned()));
    }
    // Its last line ends, as prerequisites were first published.
    DESCRIBED.write(&lines, source).ended()
}

/// Whether a prerequisite's record says it refuses an install: needed,
/// and not holding.
pub fn refuses(spec: &str) -> bool {
    let read = store::Read::of(spec.as_bytes());
    read.get("needed") == Some("yes") && read.get("holds") == Some("false")
}
