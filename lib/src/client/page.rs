// SPDX-License-Identifier: MPL-2.0

//! A continuation points at the last row the reader received. That
//! convention works even if the next row disappears before the next call.
use super::{Collection, Invalid, ScopedAddress};
use crate::{Reading, foundation::record::Stored};
use std::borrow::Cow;

/// Locate a disclosed value without decoding its fields or inferring
/// authority from its name. Encoded records can lend their existing key.
pub trait Located {
    /// Complete identity, including the instance.
    fn location(&self) -> Cow<'_, ScopedAddress>;
}

impl<B, P> Located for Stored<B, P> {
    fn location(&self) -> Cow<'_, ScopedAddress> {
        Cow::Borrowed(&self.key)
    }
}

impl Located for Reading {
    fn location(&self) -> Cow<'_, ScopedAddress> {
        let address = self.address();
        Cow::Owned(ScopedAddress::of(&address.type_name, &address.id))
    }
}

/// One piece of a listing. Pass `next` unchanged to the next call.
#[derive(Debug, PartialEq, Eq)]
pub struct Page<T> {
    /// Only the visible records of the requested collection.
    pub rows: Vec<T>,
    /// The last address on this page, present only if there is more.
    pub next: Option<String>,
}

impl<T: Located> Page<T> {
    /// Build a page from already disclosed rows in address order. Apply
    /// the collection and cursor before counting rows or measuring bytes.
    /// Only a further visible row justifies sending a continuation.
    ///
    /// A byte budget is optional. Admit a single oversized first row to
    /// make progress. The source enforces any hard per-record size limit.
    pub fn select(
        rows: impl IntoIterator<Item = T>,
        collection: &Collection,
        after: Option<&str>,
        limit: u32,
        budget: Option<usize>,
        size: impl Fn(&T) -> usize,
    ) -> Self {
        let mut page = Self {
            rows: Vec::new(),
            next: None,
        };
        let mut used = 0usize;
        for row in rows {
            let key = row.location();
            if !key.is_in(collection)
                || after.is_some_and(|cursor| key.to_string().as_str() <= cursor)
            {
                continue;
            }
            if budget.is_some() {
                used = used.saturating_add(size(&row));
            }
            let full = (limit != 0 && page.rows.len() >= limit as usize)
                || budget.is_some_and(|bound| used > bound);
            if full && let Some(last) = page.rows.last() {
                page.next = Some(last.location().to_string());
                break;
            }
            page.rows.push(row);
        }
        page
    }

    /// Check each reply before handing any part of it to a caller.
    /// A repeated cursor otherwise turns a complete listing into a loop.
    pub(super) fn check(
        &self,
        collection: &Collection,
        after: Option<&str>,
        limit: u32,
    ) -> Result<(), Invalid> {
        if limit != 0 && self.rows.len() > limit as usize {
            return Err(Invalid::Limit);
        }
        let mut last: Option<Cow<'_, ScopedAddress>> = None;
        for row in &self.rows {
            let key = row.location();
            if !key.is_in(collection) {
                return Err(Invalid::Scope);
            }
            if let Some(previous) = &last {
                if key.id <= previous.id {
                    return Err(Invalid::Order);
                }
            } else if after.is_some_and(|cursor| key.to_string().as_str() <= cursor) {
                return Err(Invalid::Order);
            }
            last = Some(key);
        }
        if let Some(next) = &self.next
            && last.is_none_or(|key| key.to_string() != *next)
        {
            return Err(Invalid::Cursor);
        }
        Ok(())
    }
}
