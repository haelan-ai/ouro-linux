// SPDX-License-Identifier: MPL-2.0

//! An installed extension can supply a program only while it is mounted.
//! Recompute each namespace's `satisfied` condition at startup and whenever
//! the store reports a change to the set of mounted extensions.

use std::sync::Arc;

use store::Store;

/// Subscribe before reading the inventory so a concurrent mount change
/// will trigger another pass even if it happens during this one.
pub(super) fn watch(store: Arc<Store>, inventory: Arc<plugin::Inventory>) {
    let extensions = store::Collection::of("storage.Extension.v1.state");
    let events = store.watch(&extensions);
    std::thread::spawn(move || {
        loop {
            let carried: Vec<plugin::Declaration> = inventory
                .programs()
                .iter()
                .filter(|declaration| {
                    declaration.extension.as_ref().is_none_or(|extension| {
                        store
                            .get(&store::Key::new("storage", &extensions.r#type, extension))
                            .is_some_and(|record| {
                                store::Read::of(&record.spec).get("mount").is_some()
                            })
                    })
                })
                .cloned()
                .collect();
            // A program with no namespace of its own can still describe
            // itself under its signed program name.
            for declaration in carried.iter().filter(|d| d.namespaces.is_empty()) {
                if let Err(why) = store.describe_declared(
                    &plugin::satisfied::program_namespace(declaration),
                    &declaration.description,
                ) {
                    println!("state: {why}");
                }
            }
            for (namespace, gaps) in plugin::satisfied::by_namespace(&carried) {
                // Link the condition to the programs writing this namespace.
                let programs: Vec<String> = carried
                    .iter()
                    .filter(|declaration| {
                        if declaration.namespaces.is_empty() {
                            plugin::satisfied::program_namespace(declaration) == namespace
                        } else {
                            declaration.namespaces.contains(&namespace)
                        }
                    })
                    .map(|declaration| {
                        store::Key::of("node.Program.v1.state", &declaration.name).to_string()
                    })
                    .collect();
                if let Err(why) = store.own_condition(
                    &namespace,
                    store::SATISFIED,
                    gaps.is_empty(),
                    &gaps.join("; "),
                    &programs,
                ) {
                    println!("state: {why}");
                }
            }
            if events.recv().is_err() {
                return;
            }
        }
    });
}
