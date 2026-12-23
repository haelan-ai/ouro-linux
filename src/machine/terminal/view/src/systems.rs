// SPDX-License-Identifier: MPL-2.0

//! The node's programs by system and layer, as the node publishes them in
//! `node/node.System.v1.state/<system>`: each system's `layer` and the
//! `programs` init runs for it. cli keeps no table of its own; it only
//! knows the order of the layers, from the bottom up.

use std::collections::BTreeMap;

/// The type whose records are the node's programs.
pub const PROGRAMS: &str = "node.Program.v1.state";
/// The type each system is published as.
pub const SYSTEMS: &str = "node.System.v1.state";

/// The layers, from the bottom up. One the node names that isn't here
/// goes last.
const LAYERS: [&str; 6] = [
    "security", "machine", "control", "service", "access", "test",
];

/// Where a program sits: its layer and its system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub layer: String,
    pub system: String,
}

/// Every program's place, from `records`, each a type, an ID and a spec:
/// the node's published systems.
pub fn places<'a>(
    records: impl IntoIterator<Item = (&'a str, &'a str, &'a [u8])>,
) -> BTreeMap<String, Place> {
    let mut places = BTreeMap::new();
    for (r#type, system, spec) in records {
        if r#type != SYSTEMS {
            continue;
        }
        let field = |name: &str| {
            crate::values(spec, name)
                .into_iter()
                .next()
                .unwrap_or_default()
        };
        let layer = field("layer");
        for program in field("programs").split(',').filter(|p| !p.is_empty()) {
            places.insert(
                program.to_owned(),
                Place {
                    layer: layer.clone(),
                    system: system.to_owned(),
                },
            );
        }
    }
    places
}

/// Where a layer goes, from the bottom up.
pub fn rank(layer: &str) -> usize {
    LAYERS
        .iter()
        .position(|known| *known == layer)
        .unwrap_or(LAYERS.len())
}

/// How `program` is ordered: by its layer, then its system, then its name;
/// one with no place goes last.
pub fn order(places: &BTreeMap<String, Place>, program: &str) -> (usize, String, String) {
    match places.get(program) {
        Some(place) => (rank(&place.layer), place.system.clone(), program.to_owned()),
        None => (LAYERS.len() + 1, String::new(), program.to_owned()),
    }
}

/// `program` by its system too, `storage/devices`, when the names differ.
pub fn label(places: &BTreeMap<String, Place>, program: &str) -> String {
    match places.get(program) {
        Some(place) if place.system != program => format!("{}/{program}", place.system),
        _ => program.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_go_by_layer_then_system() {
        let systems = [
            (
                SYSTEMS,
                "storage",
                &b"layer: machine\nprograms: devices,volumes\nsource: kernel\n"[..],
            ),
            (SYSTEMS, "trust", b"layer: security\nprograms: trust\n"),
            (SYSTEMS, "api", b"layer: access\nprograms: api\n"),
            (PROGRAMS, "devices", b"state: running\n"),
        ];
        let places = places(systems);
        let mut programs = vec!["api", "volumes", "orphan", "devices", "trust"];
        programs.sort_by_key(|program| order(&places, program));
        assert_eq!(programs, ["trust", "devices", "volumes", "api", "orphan"]);
        assert_eq!(label(&places, "devices"), "storage/devices");
        assert_eq!(label(&places, "trust"), "trust");
        assert_eq!(label(&places, "orphan"), "orphan");
    }
}
