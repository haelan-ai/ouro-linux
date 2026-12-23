// SPDX-License-Identifier: MPL-2.0

//! A facet names the aspect of a subject. The behavior is checked when a
//! schema binds that facet. Neither the string nor the behavior grants access.
use super::super::{Behavior, Behavior::*, Category::Facet};
use super::rules::{DESCRIBE, GRANT};

crate::library! { pub FACETS in "foundation" {
    CONFIGURATION: "configuration", 1, Facet(Configuration), "What someone wants to keep in effect.", [];
    EFFECTIVE: "effective", 1, Facet(Observation), "What the owner accepted after resolving a configuration.", [CONFIGURATION.key];
    STATE: "state", 1, Facet(Observation), "What the writer currently observes.", [];
    TELEMETRY: "telemetry", 1, Facet(Observation), "Facts and measurements reported by an observer.", [];
    CONDITION: "condition", 1, Facet(Observation), "Whether a requirement holds and the reason for that judgment.", [];
    CHECK: "check", 1, Facet(Request), "A question addressed to a participant.", [];
    ACTION: "action", 1, Facet(Request), "A request for a participant to act.", [];
    RESULT: "result", 1, Facet(Observation), "An answer to an identified request.", [CHECK.key, ACTION.key];
    DEFINITION: "definition", 1, Facet(Observation), "A meaning another description can use.", [DESCRIBE.key];
    SECRET: "secret", 1, Facet(Secret), "A value that requires separate permission to retrieve.", [GRANT.key];
}}

/// The minimum contract declared by a standard facet. This never
/// determines a grant, the class of an existing row, or a writer.
pub const fn behavior(name: &str) -> Option<Behavior> {
    match facet(name) {
        Some((_, behavior)) => Some(behavior),
        None => None,
    }
}

/// Look up a standard facet together with the precise edition it names.
/// A caller can propose this binding but still has to resolve it.
pub const fn facet(name: &str) -> Option<(super::super::declaration::Key, Behavior)> {
    let mut pos = 0;
    while pos < FACETS.len() {
        let item = &FACETS[pos];
        if let Facet(behavior) = item.category {
            let key = item.key.name.as_bytes();
            let input = name.as_bytes();
            if key.len() == input.len() {
                let mut i = 0;
                while i < key.len() && key[i] == input[i] {
                    i += 1;
                }
                if i == key.len() {
                    return Some((item.key, behavior));
                }
            }
        }
        pos += 1;
    }
    None
}
