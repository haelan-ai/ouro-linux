// SPDX-License-Identifier: MPL-2.0

//! Some hosts grant operations across a namespace or a kind. The host
//! decodes that grant from authenticated data. The schema's behavior
//! decides which operations exist. A grant never changes that behavior.
//!
//! A configuration writer can see the configuration it edits. A secret
//! always needs an explicit read of its kind. For a delegated operation,
//! check each original grant with [super::permits] and [may].
use crate::{Behavior, foundation::record::names};

/// A program can sometimes read its own reports. That local entitlement
/// can stand in for the program's own grant alone. A caller and any
/// further delegates still need their own permission for the operation.
/// Evaluate each original set against the same target and behavior.
pub fn delegated(
    primary: &[String],
    owns: bool,
    limits: &[Vec<String>],
    requested: impl Fn(&[String]) -> bool,
) -> bool {
    let participants = std::iter::once((owns, primary))
        .chain(limits.iter().map(|limit| (false, limit.as_slice())));
    super::permits(participants, |(owner, grants)| owner || requested(grants))
}

/// Operations that can be requested for this behavior.
pub const fn letters(behavior: Behavior) -> &'static [char] {
    match behavior {
        Behavior::Observation | Behavior::Secret => &['r'],
        Behavior::Configuration => &['r', 'w'],
        Behavior::Request => &['x'],
    }
}

/// Every permission there is, but secrets: every letter, reaching every
/// type. A secret is reached only by a permission naming its kind, such as
/// `r:garden.Passcode`.
pub const ALL: &str = "rwx";

/// Whether a permission is well formed: letters of `r`,
/// `w` and `x`, then a reach, a type name's first segments, such as
/// `rw:garden` or `x:garden.Refill` (see [`may`]).
pub fn valid(permission: &str) -> Result<(), String> {
    letters_and_reach(permission).map(drop)
}

/// Editing requires reading the configuration of the exact namespace.
/// A global request needs a grant with global reach.
pub fn may_read_config(granted: &[String], namespace: Option<&str>) -> bool {
    // A kind no namespace has, so only a reach of the namespace, or none,
    // reaches it.
    let r#type = format!("{}.*.v0", namespace.unwrap_or("*"));
    may(granted, 'r', &r#type, Behavior::Configuration)
}

/// A namespace's own description and condition names require a read of
/// that exact namespace or an unrestricted read. A namespace has no kind.
pub fn may_read_namespace(granted: &[String], namespace: &str) -> bool {
    names::is_namespace(namespace)
        && granted.iter().any(|permission| {
            letters_and_reach(permission).is_ok_and(|(letters, reach)| {
                letters.contains('r') && reach.is_none_or(|reach| reach == namespace)
            })
        })
}

/// A permission, `<letters>[:<reach>]`: its letters, of `r`, `w` and `x`,
/// and its reach, a type name's first segments, never its version, or
/// `None` for every type but secrets.
pub fn letters_and_reach(permission: &str) -> Result<(&str, Option<&str>), String> {
    let (letters, reach) = match permission.split_once(':') {
        Some((letters, reach)) => (letters, Some(reach)),
        None => (permission, None),
    };
    let known = !letters.is_empty()
        && letters.chars().all(|c| matches!(c, 'r' | 'w' | 'x'))
        && letters
            .char_indices()
            .all(|(at, c)| !letters[..at].contains(c));
    if !known {
        return Err(format!(
            "{permission} is no permission: letters of r, w and x, then a reach, such as rw:garden or x:garden.Refill"
        ));
    }
    if let Some(reach) = reach
        && !names::is_reach(reach)
    {
        return Err(format!(
            "{reach} is no reach: a namespace, such as garden, or one kind, such as garden.Meter, never a version"
        ));
    }
    Ok((letters, reach))
}

/// Whether `granted`, a holder's permissions, lets it do `letter` (`r`,
/// `w` or `x`) to the type `type` of class `class`: the class allows the
/// letter, and a permission holds it and reaches the type, by its
/// namespace or kind, or reaches every type with no reach; a secret only
/// by a permission naming its kind. A `w` that reaches a namespace also
/// reads its config, since an edit is made against it.
pub fn may(granted: &[String], letter: char, r#type: &str, class: Behavior) -> bool {
    if !letters(class).contains(&letter) {
        return false;
    }
    let kind = names::qualified_kind(r#type);
    let namespace = names::namespace(r#type);
    granted.iter().any(|permission| {
        let Ok((letters, reach)) = letters_and_reach(permission) else {
            return false;
        };
        let reaches = match (reach, class) {
            (Some(reach), Behavior::Secret) => reach == kind,
            (None, Behavior::Secret) => false,
            (None, _) => true,
            (Some(reach), _) => reach == namespace || reach == kind,
        };
        let reads_its_config = letter == 'r'
            && class == Behavior::Configuration
            && letters.contains('w')
            && reach.is_none_or(|reach| names::scope(reach) == namespace);
        (reaches && letters.contains(letter)) || reads_its_config
    })
}

/// Compare letters and reach. A class can require an explicit kind even
/// when a wider line covers this spelling. Use [`may`] for that decision.
pub fn covers(wide: &str, narrow: &str) -> bool {
    let (Ok((wide_letters, wide_reach)), Ok((letters, reach))) =
        (letters_and_reach(wide), letters_and_reach(narrow))
    else {
        return false;
    };
    let reaches = match (wide_reach, reach) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(wide), Some(narrow)) => narrow == wide || names::scope(narrow) == wide,
    };
    reaches && letters.chars().all(|c| wide_letters.contains(c))
}

/// The lines of either set covered by a line of the other. Retain both
/// original sets for class-dependent access. In particular, a secret
/// requires the kind to be named by both original grants.
pub fn intersect(a: &[String], b: &[String]) -> Vec<String> {
    let mut both: Vec<String> = a
        .iter()
        .filter(|p| b.iter().any(|q| covers(q, p)))
        .chain(b.iter().filter(|p| a.iter().any(|q| covers(q, p))))
        .cloned()
        .collect();
    both.sort();
    both.dedup();
    both
}

/// Whether `granted` lets its holder change any config at all.
pub fn may_apply_some(granted: &[String]) -> bool {
    granted.iter().any(|permission| {
        letters_and_reach(permission).is_ok_and(|(letters, _)| letters.contains('w'))
    })
}
