// SPDX-License-Identifier: MPL-2.0

/// Declare versioned terms under one publisher. Each row expands into
/// [`Definition::new`](crate::Definition::new) and one
/// [`using`](crate::Definition::using) call per prerequisite. The result
/// is a vector of proposals with no authority to install itself.
///
/// ```
/// use ouro::{Category, Definition, Key, library, standard};
/// let garden = library! { "garden" {
///     drops(1): Category::Unit, "Drops delivered.", [standard::count()];
/// }};
/// let direct = Definition::new(Key::new("garden", "drops", 1),
///     Category::Unit, "Drops delivered.").using(standard::count());
/// assert_eq!(garden, vec![direct]);
/// ```
#[macro_export]
macro_rules! library {
    // The static form supports constant field declarations. Both forms
    // produce the same owned definitions at the admission boundary.
    ($vis:vis $list:ident in $namespace:literal {
        $( $id:ident : $name:expr, $version:expr, $category:expr, $description:expr, [$($uses:expr),* $(,)?]; )+
    }) => {
        $( #[doc = concat!("Declaration of ", stringify!($id), ".")] $vis const $id: $crate::foundation::declaration::Definition = $crate::foundation::declaration::Definition {
            key: $crate::foundation::declaration::Key::new($namespace, $name, $version),
            category: $category, description: $description, uses: &[$($uses),*],
        }; )+
        /// The declarations in the order in which they must be checked.
        $vis const $list: &[$crate::foundation::declaration::Definition] = &[$($id),+];
    };

    ($namespace:literal { $(
        $name:ident ($version:literal): $category:expr, $description:expr, [$($parent:expr),* $(,)?];
    )+ }) => {
        // Each repetition produces one ordinary Definition. Preserve source order
        // so the same ordered validation applies to a hand-written vector. The
        // $crate paths refer to the defining library even when imported under
        // another name.
        ::std::vec![$(
            $crate::Definition::new(
                $crate::Key::new($namespace, stringify!($name), $version),
                $category, $description,
            )$(.using($parent))*
        ),+]
    };
}
