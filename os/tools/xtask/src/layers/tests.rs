// SPDX-License-Identifier: MPL-2.0

use super::*;
use std::path::Path;

const PROTOCOL_ALONE: &str = "[package]\nname = \"protocol\"\n\n[lib]\ndoctest = false\n";
const PLATFORM_ON_PROTOCOL: &str =
    "[package]\nname = \"platform\"\n\n[dependencies]\nprotocol = { path = \"../contract\" }\n";
const CONTROLLERS_ON_PLATFORM: &str =
    "[package]\nname = \"controllers\"\n\n[dependencies]\nplatform = { path = \"../machine\" }\n";

#[test]
fn the_layers_as_they_stand_hold() {
    assert!(
        broken(
            PROTOCOL_ALONE,
            PLATFORM_ON_PROTOCOL,
            CONTROLLERS_ON_PLATFORM
        )
        .is_empty()
    );
    let manifest = |name: &str| fs::read_to_string(root().join(name).join("Cargo.toml")).unwrap();
    assert_eq!(
        broken(
            &manifest(PROTOCOL_FOLDER),
            &manifest(PLATFORM_FOLDER),
            &manifest(CONTROLLERS_FOLDER)
        ),
        Vec::<String>::new()
    );
}

#[test]
fn a_protocol_that_depends_on_the_workspace_breaks_the_order() {
    let protocol = format!(
        "{PROTOCOL_ALONE}\n[dev-dependencies]\nhistory = {{ path = \"../state/history\" }}\n"
    );
    assert_eq!(
        broken(&protocol, PLATFORM_ON_PROTOCOL, CONTROLLERS_ON_PLATFORM),
        ["protocol depends on history"]
    );
    let protocol = format!(
        "{PROTOCOL_ALONE}\n[target.'cfg(unix)'.dependencies.store]\npath = \"../state/store\"\n"
    );
    assert_eq!(
        broken(&protocol, PLATFORM_ON_PROTOCOL, CONTROLLERS_ON_PLATFORM).len(),
        1
    );
}

#[test]
fn a_protocol_with_any_dependency_at_all_breaks_the_order() {
    for table in [
        "dependencies",
        "dev-dependencies",
        "build-dependencies",
        "target.'cfg(unix)'.dependencies",
    ] {
        let protocol = format!("{PROTOCOL_ALONE}\n[{table}]\nlibc = \"0.2\"\n");
        assert_eq!(
            broken(&protocol, PLATFORM_ON_PROTOCOL, CONTROLLERS_ON_PLATFORM),
            ["protocol depends on libc"],
            "{table}"
        );
    }
}

#[test]
fn a_platform_on_its_controllers_or_controllers_without_one_breaks_the_order() {
    let platform = format!("{PLATFORM_ON_PROTOCOL}controllers = {{ path = \"../systems\" }}\n");
    assert_eq!(
        broken(PROTOCOL_ALONE, &platform, CONTROLLERS_ON_PLATFORM),
        ["platform depends on controllers"]
    );
    let controllers = "[package]\nname = \"controllers\"\n";
    assert_eq!(
        broken(PROTOCOL_ALONE, PLATFORM_ON_PROTOCOL, controllers),
        ["controllers doesn't depend on platform"]
    );
}

#[test]
fn a_protocol_library_that_reaches_the_machine_is_named_with_what_it_reaches() {
    let graph: BTreeMap<String, BTreeSet<String>> = [
        ("config", vec!["store", "history"]),
        ("store", vec!["release", "attest"]),
        ("attest", vec!["tpm"]),
        ("history", vec![]),
    ]
    .into_iter()
    .map(|(name, needs)| {
        (
            name.to_owned(),
            needs.into_iter().map(str::to_owned).collect(),
        )
    })
    .collect();
    let reached = machine_reached(&graph);
    let set = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<BTreeSet<_>>();
    assert_eq!(reached.get("config"), Some(&set(&["attest", "tpm"])));
    assert_eq!(reached.get("store"), Some(&set(&["attest", "tpm"])));
    assert_eq!(reached.get("history"), None);
}

/// Edges from `(from, to, dev)` folders.
fn made_up(edges: &[(&str, &str, bool)]) -> Vec<Edge> {
    edges
        .iter()
        .map(|(from, to, dev)| Edge {
            from: PathBuf::from(from),
            to: PathBuf::from(to),
            dev: *dev,
        })
        .collect()
}

#[test]
fn the_folders_as_they_stand_hold() {
    let edges = graph::read().unwrap().edges;
    assert_eq!(inspect(&edges).direction, Vec::<String>::new());
    assert_eq!(inspect(&edges).gateway, Vec::<String>::new());
}

#[test]
fn a_crate_reaching_past_a_gateway_breaks_the_order() {
    let edges = made_up(&[
        // Through the gateway, and inside one layer: both hold.
        ("src/host/client", "src/machine", false),
        ("src/boot/slots", "src/machine/security/pki", false),
        // Past it, for code or for tests: broken.
        ("src/host/client", "src/machine/security/pki", false),
        ("src/inference/lib/transformer", "src/systems/network", true),
        // The build tools, shared libraries and explicit gateway exceptions.
        ("tools/xtask", "src/machine/security/attest", false),
        ("src/state/store", "src/machine/security/pki", false),
        ("src/host/client", "src/machine/storage/layout", false),
    ]);
    assert_eq!(
        inspect(&edges).gateway,
        [
            "src/host/client depends on src/machine/security/pki, past src/machine/'s gateway",
            "src/inference/lib/transformer depends on src/systems/network (for its tests), past src/systems/'s gateway",
        ]
    );
}

#[test]
fn anything_outside_tools_on_anything_in_it_breaks_the_order() {
    let edges = made_up(&[
        ("tools/xtask", "src/systems/network", false),
        ("tests/fixtures/client", "src/machine/security/tpm", false),
        ("src/systems/network", "tests/fixtures/client", false),
        ("src/machine/security/attest", "tools/xtask", true),
    ]);
    assert_eq!(
        inspect(&edges).direction,
        [
            "src/systems/network depends on tests/fixtures/client, which is forbidden from Controllers to Tools",
            "src/machine/security/attest depends on tools/xtask (for its tests), which is forbidden from Platform to Tools",
        ]
    );
}

#[test]
fn anything_under_platform_on_anything_under_controllers_breaks_the_order() {
    let edges = made_up(&[
        ("src/systems/network", "src/machine/linux/syscall", false),
        ("src/boot/slots", "src/systems/node", false),
        (
            "src/machine/terminal/view",
            "src/systems/network/dhcp",
            true,
        ),
    ]);
    assert_eq!(
        inspect(&edges).direction,
        [
            "src/boot/slots depends on src/systems/node, which is forbidden from Platform to Controllers",
            "src/machine/terminal/view depends on src/systems/network/dhcp (for its tests), which is forbidden from Platform to Controllers",
        ]
    );
}

#[test]
fn anything_below_the_reasoning_on_anything_under_it_breaks_the_order() {
    let edges = made_up(&[
        ("src/inference/service", "src/systems/network", false),
        ("src/host/client", "src/inference/lib/transformer", false),
        ("tools/xtask", "src/inference/lib/gguf", false),
        ("src/contract", "src/inference/service", false),
        ("src/state/api", "src/inference/service", false),
        ("src/systems/node", "src/inference/lib/transformer", true),
        ("src/state/store", "src/inference/service", false),
    ]);
    assert_eq!(
        inspect(&edges).direction,
        [
            "src/contract depends on src/inference/service, which is forbidden from Protocol to Reasoning",
            "src/state/api depends on src/inference/service, which is forbidden from Platform to Reasoning",
            "src/systems/node depends on src/inference/lib/transformer (for its tests), which is forbidden from Controllers to Reasoning",
            "src/state/store depends on src/inference/service, which is forbidden from Records to Reasoning",
        ]
    );
}

#[test]
fn anything_below_the_clients_on_anything_under_them_breaks_the_order() {
    let edges = made_up(&[
        ("src/host/client", "src/host/erofs", false),
        ("tools/xtask", "src/host/client", false),
        ("src/state/api", "src/host/client", false),
        ("src/inference/service", "src/host/erofs", true),
        ("src/state/config", "src/host/client", false),
    ]);
    assert_eq!(
        inspect(&edges).direction,
        [
            "src/state/api depends on src/host/client, which is forbidden from Platform to Clients",
            "src/inference/service depends on src/host/erofs (for its tests), which is forbidden from Reasoning to Clients",
            "src/state/config depends on src/host/client, which is forbidden from Records to Clients",
        ]
    );
}

#[test]
fn what_the_layers_reach_in_plugins_and_libraries_is_said() {
    let edges = made_up(&[
        ("src/state/api", "plugins/cluster/members", false),
        ("src/systems/time", "src/state/config", false),
        ("src/systems/time", "src/state/harness", true),
        ("tools/xtask", "plugins/cluster/members", false),
    ]);
    assert_eq!(
        inspect(&edges).notes,
        [
            "note: src/state/api depends on plugins/cluster/members without a declared role",
            "note: 2 dependencies from node packages to shared record libraries",
        ]
    );
}

#[test]
fn dependencies_read_every_form_with_their_paths() {
    let manifest = "[package]\nname = \"x\"\n\n[dependencies]\na = { path = \"../a\" }\nb = \"1\"\nc.workspace = true\n\n[dev-dependencies]\nd = { version = \"1\", path = \"../d\" }\n\n[dependencies.e]\npath = \"../e\"\n";
    let found = dependencies(manifest);
    let summary: Vec<(String, Option<String>, bool)> =
        found.into_iter().map(|d| (d.name, d.path, d.dev)).collect();
    assert_eq!(
        summary,
        [
            ("a".into(), Some("../a".into()), false),
            ("b".into(), None, false),
            ("c".into(), None, false),
            ("d".into(), Some("../d".into()), true),
            ("e".into(), Some("../e".into()), false),
        ]
    );
}

#[test]
fn every_role_has_a_known_home_and_gateway() {
    use role::Access;

    for (path, role) in [
        ("src/boot/init", Role::Platform),
        ("src/boot/slots", Role::Platform),
        ("src/machine/linux/drivers", Role::Platform),
        ("src/node/cluster/chunks", Role::Platform),
        ("src/state/api", Role::Platform),
        ("src/state/service", Role::Platform),
        ("src/state/journal", Role::Platform),
        ("src/state/store", Role::Records),
        ("src/state/yaml", Role::Records),
        ("src/systems/time", Role::Controllers),
        ("src/inference/service", Role::Reasoning),
        ("src/host/client", Role::Clients),
        ("tests/fixtures/client", Role::Tools),
        ("tests/lab", Role::Tools),
        ("examples/plugins/lookup", Role::Tools),
        ("tools/xtask", Role::Tools),
    ] {
        let path = Path::new(path);
        assert_eq!(Role::of(path), Some(role), "{}", path.display());
        assert_eq!(role.access(path), Access::Inner);
    }

    for role in [
        Role::Protocol,
        Role::Platform,
        Role::Controllers,
        Role::Reasoning,
        Role::Clients,
    ] {
        let path = Path::new(role.gateway().unwrap());
        assert_eq!(Role::of(path), Some(role));
        assert_eq!(role.access(path), Access::Gateway);
    }
    for (path, role) in [
        ("src/machine/storage/layout", Role::Platform),
        ("src/machine/terminal/wizard", Role::Platform),
        ("src/machine/terminal/view", Role::Platform),
        ("src/node/cluster/members", Role::Platform),
    ] {
        let path = Path::new(path);
        assert_eq!(Role::of(path), Some(role));
        assert_eq!(role.access(path), Access::Exception);
        assert_eq!(role.access(&path.join("child")), Access::Inner);
    }
}

#[test]
fn unknown_or_ambiguous_packages_have_no_implicit_privileges() {
    for path in [
        "unclaimed",
        "src",
        "src/new",
        "src/contract/other",
        "src/state",
        "src/state/other",
        "src/hostile",
        "src/tools",
        "examples/../src/machine",
        "/tools/xtask",
    ] {
        assert_eq!(Role::of(Path::new(path)), None, "{path}");
        let edges = made_up(&[(path, "src/host", false), ("tools/xtask", path, true)]);
        assert_eq!(inspect(&edges).direction.len(), 2);
    }
}

#[test]
fn moving_packages_under_the_same_parent_does_not_open_a_gateway() {
    let edges = made_up(&[
        ("src/systems/kernel", "src/state/service", false),
        ("src/systems/kernel", "src/state/api", true),
        ("src/systems/kernel", "src/boot/slots", false),
        ("src/systems/kernel", "src/node/trust", false),
        ("src/systems/kernel", "src/state/store", false),
        ("src/systems/kernel", "src/machine", true),
    ]);
    let report = inspect(&edges);
    assert!(report.direction.is_empty());
    assert_eq!(report.gateway.len(), 4);
    assert!(
        report
            .gateway
            .iter()
            .all(|line| line.contains("src/machine/'s gateway"))
    );

    let edges = made_up(&[
        ("src/state/store", "src/systems", false),
        ("src/state/service", "src/systems", true),
        ("src/node/trust", "examples", true),
        ("src/boot/init", "tests/lab", false),
        ("src/contract", "src/node/cluster/members", false),
    ]);
    assert_eq!(inspect(&edges).direction.len(), edges.len());
}

#[test]
fn dependency_decisions() {
    use role::Access;
    use std::fmt::Write;

    // Include even an exception on the wrong side of a boundary. A rule
    // that only worked for the packages we ship would miss those cases.
    let roles = [
        Role::Protocol,
        Role::Platform,
        Role::Controllers,
        Role::Reasoning,
        Role::Clients,
        Role::Records,
        Role::Tools,
    ];
    let mut rows = String::from("from\tto\taccess\tallowed\n");
    for from in roles {
        for to in roles {
            for access in [Access::Gateway, Access::Inner, Access::Exception] {
                let allowed = from.decide(to, access) == Decision::Allowed;
                writeln!(rows, "{from:?}\t{to:?}\t{access:?}\t{}", u8::from(allowed)).unwrap();
            }
        }
    }
    assert_eq!(rows.lines().count(), 148);
    if let Some(path) = std::env::var_os("LAYERS_OUT") {
        fs::write(path, rows.to_ascii_lowercase()).unwrap();
    }
}
