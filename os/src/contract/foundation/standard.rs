// SPDX-License-Identifier: MPL-2.0

//! The release and every contributor use the same ordered declarations.
pub use systems::foundation::standard::{behavior, facet, terms::*};

/// Read-only bootstrap vocabulary, checked by the same intake as any extension.
pub fn catalog() -> &'static super::Catalog {
    static CATALOG: std::sync::OnceLock<super::Catalog> = std::sync::OnceLock::new();
    CATALOG.get_or_init(|| {
        super::Catalog::default()
            .extend(ALL, |key| key.namespace == FACT.key.namespace)
            .expect("valid standard vocabulary")
    })
}
