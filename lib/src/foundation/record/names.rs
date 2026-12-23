// SPDX-License-Identifier: MPL-2.0

//! Record type names. A namespace is a path of lowercase-initial words.
//! The first uppercase-initial word names the kind. Its version and
//! facets follow. A namespace path decides identity, never inheritance.

/// A namespace, kind, positive version and optional facet. A link names a type.
/// Its spelling never supplies a read permission or an observation.
pub const fn is_type(text: &str) -> bool {
    grammar(text, false)
}

/// Only schema templates may substitute a namespace or kind at binding time.
pub const fn is_template(text: &str) -> bool {
    grammar(text, true)
}

const fn grammar(text: &str, template: bool) -> bool {
    let text = text.as_bytes();
    let mut parts = 0;
    let mut from = 0;
    while from <= text.len() {
        let mut end = from;
        while end < text.len() && text[end] != b'.' {
            end += 1;
        }
        // Every lower-initial segment before the kind is part of its
        // namespace. The kind, version and optional facet still follow.
        if parts == 1
            && end > from
            && text[from].is_ascii_lowercase()
            && every(text, from, end, b'a')
        {
            from = end + 1;
            continue;
        }
        let good = end > from
            && match parts {
                0 => {
                    (template && end - from == 11 && every_is(text, from, b"<namespace>"))
                        || (text[from].is_ascii_lowercase() && every(text, from, end, b'a'))
                }
                1 => {
                    (template && end - from == 6 && every_is(text, from, b"<kind>"))
                        || (text[from].is_ascii_uppercase() && every(text, from, end, b'a'))
                }
                2 => {
                    text[from] == b'v'
                        && end > from + 1
                        && text[from + 1] != b'0'
                        && every(text, from + 1, end, b'0')
                }
                // The document body and the store's generated views are
                // not independent record facets.
                3 => {
                    text[from].is_ascii_lowercase()
                        && every(text, from, end, b'a')
                        && !(end - from == 4 && every_is(text, from, b"spec"))
                        && !(end - from == 6
                            && (every_is(text, from, b"schema") || every_is(text, from, b"series")))
                }
                _ => false,
            };
        if !good {
            return false;
        }
        parts += 1;
        from = end + 1;
    }
    parts == 3 || parts == 4
}

/// Whether every byte of `text[from..to]` is alphanumeric (`kind` `a`) or
/// a digit (`0`), in a `const`.
const fn every(text: &[u8], from: usize, to: usize, kind: u8) -> bool {
    let mut at = from;
    while at < to {
        let fits = match kind {
            b'0' => text[at].is_ascii_digit(),
            _ => text[at].is_ascii_alphanumeric(),
        };
        if !fits {
            return false;
        }
        at += 1;
    }
    true
}

/// Whether `text` holds `word` from `from`, in a `const`.
const fn every_is(text: &[u8], from: usize, word: &[u8]) -> bool {
    let mut at = 0;
    while at < word.len() {
        if text[from + at] != word[at] {
            return false;
        }
        at += 1;
    }
    true
}

/// A namespace word or a kind, according to its initial.
pub fn word(text: &str, kind: bool) -> bool {
    text.as_bytes().first().is_some_and(|first| {
        if kind {
            first.is_ascii_uppercase()
        } else {
            first.is_ascii_lowercase()
        }
    }) && text.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Every segment names a lower-initial word.
pub fn is_namespace(text: &str) -> bool {
    text.split('.').all(|part| word(part, false))
}

/// A permission reaches a whole namespace or one kind in it.
pub fn is_reach(text: &str) -> bool {
    is_namespace(text)
        || text
            .rsplit_once('.')
            .is_some_and(|(ns, kind)| is_namespace(ns) && word(kind, true))
}

/// The exact namespace a permission names, including all its segments.
pub fn scope(reach: &str) -> &str {
    match reach.rsplit_once('.') {
        Some((ns, kind)) if kind.starts_with(|c: char| c.is_ascii_uppercase()) => ns,
        _ => reach,
    }
}

/// A type or short kind name split before the kind. A namespace schema
/// has no kind. The synthetic wildcard used to check config reads names
/// all kinds in exactly one namespace.
pub fn split(name: &str) -> (&str, &str) {
    for (pos, _) in name.match_indices('.') {
        let rest = &name[pos + 1..];
        if rest.starts_with(|c: char| c.is_ascii_uppercase() || c == '*') {
            return (&name[..pos], rest);
        }
    }
    if let Some(ns) = name.strip_suffix(".schema") {
        return (ns, "schema");
    }
    // A short name can still select a namespace. It cannot identify a record type.
    name.split_once('.').unwrap_or((name, ""))
}

/// Exact publisher, including every enclosing namespace.
pub fn namespace(name: &str) -> &str {
    split(name).0
}

/// The kind alone, without its namespace, version or facets.
pub fn kind(name: &str) -> &str {
    split(name).1.split('.').next().unwrap_or_default()
}

/// The namespace and kind, as permissions name it.
pub fn qualified_kind(name: &str) -> &str {
    let (namespace, tail) = split(name);
    match tail.find('.') {
        Some(pos) => &name[..namespace.len() + 1 + pos],
        None => name,
    }
}

/// Namespace, kind, version and optional facets. An abbreviated name
/// has no version and cannot identify a stored type on its own.
pub fn versioned(name: &str) -> Option<(&str, &str, &str, Option<&str>)> {
    let (namespace, tail) = split(name);
    let mut parts = tail.splitn(3, '.');
    let (kind, version) = (parts.next()?, parts.next()?);
    let digits = version.strip_prefix('v')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((namespace, kind, version, parts.next()))
}

/// Record types include the generated schema and series views. A
/// namespace can itself publish one schema, even without a kind.
pub fn is_record_type(ty: &str) -> bool {
    let base = described(ty);
    (base != ty && is_namespace(base)) || is_type(base.strip_suffix(".series").unwrap_or(base))
}

/// The exact type described by a schema, or the original type for a
/// data row. A generated series remains distinct from its source.
pub fn described(name: &str) -> &str {
    name.strip_suffix(".schema").unwrap_or(name)
}

/// The explicit facet of a published type, if any. Neither an absent
/// facet nor an explicit one establishes a behavioral class.
pub fn facet(name: &str) -> Option<&str> {
    versioned(described(name))?.3
}

/// The versioned type before any facets.
pub fn family(name: &str) -> &str {
    match versioned(name) {
        Some((_, _, _, Some(facets))) => &name[..name.len() - facets.len() - 1],
        _ => name,
    }
}
