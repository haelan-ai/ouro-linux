// SPDX-License-Identifier: MPL-2.0

//! Parse the public command vocabulary and exercise local workflows.
//! Process tests in tests/terminal.rs cover exit status and discovery.

use super::*;
use crate::{
    arguments::*,
    commands::{
        identity::{self, ceremony, file_project, given_root, published, revocation},
        release::add_releases,
    },
    console::Level,
    help::{GROUPS, rename},
};
use host::endpoint::Endpoint;
use std::path::PathBuf;
use store::Collection;

fn parse(args: &[&str]) -> Result<Command, clap::Error> {
    command()
        .try_get_matches_from([concat!(env!("CLI"))].iter().chain(args))
        .and_then(|matches| Cli::from_arg_matches(&matches))
        .map(|cli| cli.command)
}

fn signer() -> Signer {
    Signer {
        file: std::env::var_os(concat!(env!("CLI_VARIABLE"), "_SIGNER")).map(PathBuf::from),
    }
}

fn local() -> Node {
    Node {
        node: None,
        credentials: std::env::var_os(concat!(env!("CLI_VARIABLE"), "_CREDENTIALS"))
            .map(PathBuf::from),
    }
}

#[test]
fn the_command_line_is_well_formed() {
    Cli::command().debug_assert();
    // Every command is in a group of the help, once.
    let mut grouped: Vec<&str> = GROUPS
        .iter()
        .flat_map(|(_, group)| group.iter().copied())
        .collect();
    grouped.sort();
    let mut commands: Vec<String> = command()
        .get_subcommands()
        .map(|sub| sub.get_name().to_owned())
        .collect();
    commands.sort();
    assert_eq!(grouped, commands);
}

#[test]
fn console_starts_at_the_top_of_the_api_on_this_computer() {
    let Ok(Command::Console { node, level, .. }) = parse(&["console"]) else {
        panic!("console");
    };
    // No node named: this computer's API, unless the person running the
    // tests keeps a node in use, which the tests leave alone.
    assert_eq!(node, local());
    assert_eq!(level, None);
}

#[test]
fn console_starts_at_a_namespace_or_a_type() {
    let level = |args: &[&str]| match parse(args) {
        Ok(Command::Console { level, .. }) => level,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        level(&["console", "network"]),
        Some(Level::Namespace("network".to_owned()))
    );
    assert_eq!(
        level(&["console", "network.Link.v1.configuration.schema"]),
        Some(Level::Type(Collection::of("network.Link.v1.configuration")))
    );
    let Ok(Command::Console { node, level, .. }) =
        parse(&["console", "--node", "/tmp/s.sock", "a.C.v1"])
    else {
        panic!("console");
    };
    assert_eq!(node.endpoint(), Endpoint::Socket("/tmp/s.sock".into()));
    assert_eq!(level, Some(Level::Type(Collection::of("a.C.v1"))));
}

#[test]
fn credentials_go_with_an_address() {
    let Ok(Command::Console { node, .. }) = parse(&[
        "console",
        "--credentials",
        "/tmp/me.pki",
        "--node",
        "10.0.2.15:50000",
    ]) else {
        panic!("console");
    };
    assert_eq!(
        node.endpoint(),
        Endpoint::address("10.0.2.15:50000".to_owned(), "/tmp/me.pki".into())
    );
    let Ok(Command::Fetch { node, .. }) = parse(&[
        "fetch",
        "--credentials",
        "/tmp/me.pki",
        "--node",
        "/tmp/s.sock",
        "trust.Recovery.v1.secret",
    ]) else {
        panic!("fetch");
    };
    assert_eq!(node.endpoint(), Endpoint::Socket("/tmp/s.sock".into()));
    assert!(parse(&["console", "--credentials"]).is_err());
}

#[test]
fn apply_takes_a_file_or_a_name() {
    assert_eq!(
        parse(&["apply", "models.yaml"]).unwrap(),
        Command::Apply {
            node: local(),
            signer: signer(),
            based_on: None,
            replace: false,
            output: None,
            yes: false,
            via: Vec::new(),
            target: intents::Target::File(PathBuf::from("models.yaml")),
        }
    );
    assert_eq!(
        parse(&["apply", "reboot"]).unwrap(),
        Command::Apply {
            node: local(),
            signer: signer(),
            based_on: None,
            replace: false,
            output: None,
            yes: false,
            via: Vec::new(),
            target: intents::Target::Named("reboot".to_owned()),
        }
    );
    assert!(parse(&["apply"]).is_err());
    assert!(parse(&["apply", "a.yaml", "b.yaml"]).is_err());
    assert!(parse(&["config", "apply", "a.yaml"]).is_err());
}

#[test]
fn schema_is_separate_from_yaml_documents_and_the_manual() {
    assert!(matches!(
        parse(&["get", "garden.Flow", "-o", "schema"]).unwrap(),
        Command::Get {
            output: Some(Output::Schema),
            ..
        }
    ));
}

#[test]
fn reference_takes_a_namespace_kind_or_facet() {
    for scope in [
        None,
        Some("lab.remote"),
        Some("lab.remote.Flow"),
        Some("lab.remote.Flow.check"),
    ] {
        let mut args = vec!["get", "-o", "reference"];
        args.extend(scope);
        assert_eq!(
            parse(&args).unwrap(),
            Command::Get {
                node: local(),
                address: scope.map(|s| get::Address::parse(s).unwrap()),
                output: Some(Output::Reference),
            }
        );
    }
}

#[test]
fn get_and_fetch_take_the_same_address() {
    assert_eq!(
        parse(&["get"]).unwrap(),
        Command::Get {
            node: local(),
            address: None,
            output: None,
        }
    );
    let Ok(Command::Get { output, .. }) =
        parse(&["get", "-o", "yaml", "network.Link.v1.configuration"])
    else {
        panic!("get -o yaml");
    };
    assert_eq!(output, Some(Output::Yaml));
    let Ok(Command::Get { address, .. }) =
        parse(&["get", "network.Address.v1.state/eth0:10.0.2.15/24"])
    else {
        panic!("get");
    };
    assert_eq!(address.unwrap().id.as_deref(), Some("eth0:10.0.2.15/24"));
    let Ok(Command::Fetch { address, .. }) = parse(&["fetch", "trust.Recovery.v1.secret"]) else {
        panic!("fetch");
    };
    assert_eq!(
        address.unwrap().r#type.as_deref(),
        Some("trust.Recovery.v1.secret")
    );
    assert_eq!(
        parse(&["fetch"]).unwrap(),
        Command::Fetch {
            node: local(),
            address: None
        }
    );
    assert!(parse(&["get", "a/"]).is_err());
    assert!(parse(&["recovery"]).is_err());
}

#[test]
fn upgrade_takes_a_release() {
    assert_eq!(
        parse(&["upgrade", "target/releases/boot/stamped.tar"]).unwrap(),
        Command::Upgrade {
            node: local(),
            release: Some(PathBuf::from("target/releases/boot/stamped.tar")),
        }
    );
    // With none, what the node has staged.
    assert_eq!(
        parse(&["upgrade"]).unwrap(),
        Command::Upgrade {
            node: local(),
            release: None
        }
    );
    assert_eq!(
        parse(&["stage", "r.tar"]).unwrap(),
        Command::Stage {
            node: local(),
            release: PathBuf::from("r.tar")
        }
    );
    assert!(parse(&["stage"]).is_err());
    assert!(parse(&["upgrade", "a.tar", "--extension", "target/extensions/cuda"]).is_err());
}

#[test]
fn inference_verify_requires_a_reference_and_digest() {
    let args = [
        "inference",
        "verify",
        "qwen4-35b-a3b",
        "--node",
        "haelan/conception",
        "--trace",
        "https://example.org/q.oqv",
    ];
    assert!(parse(&args).is_err());
    let digest = "a".repeat(64);
    let complete = [args.as_slice(), &["--sha256", digest.as_str()]].concat();
    assert!(matches!(parse(&complete).unwrap(),
        Command::Inference(Inference::Verify { model, sha256, .. }) if model == "qwen4-35b-a3b" && sha256 == digest));
}

#[test]
fn chat_takes_a_model_and_options() {
    assert_eq!(
        parse(&["model", "chat", "smollm"]).unwrap(),
        Command::Model(Model::Chat {
            node: local(),
            temperature: 0.7,
            seed: None,
            tokens: 0,
            model: "smollm".to_owned(),
        })
    );
    assert_eq!(
        parse(&[
            "model",
            "chat",
            "--temperature",
            "0.8",
            "--seed",
            "7",
            "--tokens",
            "64",
            "smollm"
        ])
        .unwrap(),
        Command::Model(Model::Chat {
            node: local(),
            temperature: 0.8,
            seed: Some(7),
            tokens: 64,
            model: "smollm".to_owned(),
        })
    );
    for bad in [
        &["model", "chat"][..],
        &["model", "chat", "a", "b"],
        &["model", "chat", "--temperature", "-1", "s"],
        &["model", "chat", "--tokns", "5", "s"],
        &["chat", "s"],
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn permissions_take_scopes_and_presets() {
    assert_eq!(
        permissions("network").unwrap().0,
        ["r", "w:network", "x:network.Offer"]
    );
    assert_eq!(
        permissions("network,operations").unwrap().0,
        [
            "r",
            "w:network",
            "x:network.Offer",
            "x:node.Reboot",
            "x:node.Shutdown",
            "x:boot.Upgrade"
        ]
    );
    assert_eq!(permissions("admin").unwrap().0, ["rwx"]);
    assert_eq!(
        permissions("r,w:inference.Model").unwrap().0,
        ["r", "w:inference.Model"]
    );
    assert!(permissions("w:network.Link.v1.configuration").is_err());
    assert!(permissions("read").is_err());
    assert!(
        permissions("models")
            .unwrap_err()
            .contains("a preset: network")
    );
}

#[test]
fn credentials_need_permissions() {
    let Ok(Command::Organization(Organization::Credentials { permit, file, .. })) = parse(&[
        "organization",
        "credentials",
        "--permit",
        "r,x:inference.Generation",
        "ops",
    ]) else {
        panic!("credentials");
    };
    assert_eq!(permit.0, ["r", "x:inference.Generation"]);
    assert_eq!(file, None);
    let Ok(Command::Organization(Organization::Credentials { permit, .. })) = parse(&[
        "organization",
        "credentials",
        "--permit",
        "all",
        "admin",
        "x.pki",
    ]) else {
        panic!("credentials");
    };
    assert_eq!(permit.0, ["rwx"]);
    assert!(parse(&["organization", "credentials", "admin"]).is_err());
    assert!(parse(&["organization", "credentials", "--permit", "fly", "admin"]).is_err());
    assert!(parse(&["credentials", "--permit", "all", "admin"]).is_err());
}

#[test]
fn apply_signs_as_the_signer_named() {
    let Ok(Command::Apply { signer, .. }) =
        parse(&["apply", "--signer", "target/ops.signer.pki", "reboot"])
    else {
        panic!("apply");
    };
    assert_eq!(signer.file, Some(PathBuf::from("target/ops.signer.pki")));
    let Ok(Command::Apply { based_on, .. }) = parse(&["apply", "--based-on", "3f2a", "fix.yaml"])
    else {
        panic!("apply");
    };
    assert_eq!(based_on.as_deref(), Some("3f2a"));
    let Ok(Command::Organization(Organization::Signer { name, file, .. })) =
        parse(&["organization", "signer", "ops"])
    else {
        panic!("signer");
    };
    assert_eq!((name.as_str(), file), ("ops", None));
    assert!(host::signer::unsigned(false, "network: config must be signed").contains("--signer"));
    assert!(host::signer::unsigned(true, "config must be signed").is_empty());
}

#[test]
fn a_revocation_names_the_certificate_by_its_serial() {
    let dir = std::env::temp_dir().join(format!(
        concat!(env!("CLI"), "-revoke-{}"),
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let ceremony = host::ceremony::Ceremony::new(&dir);
    ceremony.make().unwrap();
    let signer = ceremony.signer("ops").unwrap();
    let file = dir.join("ops.signer.pki");
    std::fs::write(&file, signer.encode()).unwrap();
    let document = revocation(&file, Some("left")).unwrap();
    let der = platform::release::der(&signer.certificate).unwrap();
    let serial = platform::release::serial(&der).unwrap();
    // The value alone, no DER tag or length before it: the
    // certificate holds exactly an INTEGER of those bytes. (A random
    // serial may itself begin 02, so its first digits prove nothing.)
    let bytes: Vec<u8> = (0..serial.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&serial[at..at + 2], 16).unwrap())
        .collect();
    let integer = [&[0x02, bytes.len() as u8][..], &bytes].concat();
    assert!(
        der.windows(integer.len()).any(|window| window == integer),
        "{serial}"
    );
    assert!(
        document.contains(&format!("  serial: {serial}\n")),
        "{document}"
    );
    assert!(
        document.contains(&format!("  name: ops-{}\n", &serial[..8])),
        "{document}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn focus_takes_a_record_and_may_follow_it() {
    let Ok(Command::Focus { address, watch, .. }) =
        parse(&["focus", "network.Resolver.v1.configuration", "--watch"])
    else {
        panic!("focus");
    };
    assert_eq!(
        (address.as_str(), watch),
        ("network.Resolver.v1.configuration", true)
    );
}

#[test]
fn help_says_the_built_name() {
    let name = host::NAME;
    assert_eq!(
        rename("until cli lock, in ~/.cli/intents, or CLI_HOME; clients/cli stays"),
        format!(
            "until {name} lock, in ~/.{name}/intents, or {}_HOME; clients/cli stays",
            host::VARIABLES
        )
    );
}

#[test]
fn an_envelope_reaches_members_through_via() {
    let Ok(Command::Apply { via, .. }) =
        parse(&["apply", "--via", "10.0.2.15=127.0.0.1:50123", "upgrade"])
    else {
        panic!("apply --via");
    };
    assert_eq!(
        cluster::via(&via).unwrap()["10.0.2.15:50000"],
        "127.0.0.1:50123"
    );
}

#[test]
fn a_signer_may_hold_an_intent() {
    let Ok(Command::Organization(Organization::Signer { permit, .. })) = parse(&[
        "organization",
        "signer",
        "--permit",
        "w:network,x:boot.Upgrade",
        "ops",
    ]) else {
        panic!("signer");
    };
    assert_eq!(permit.0, ["w:network", "x:boot.Upgrade"]);
}

#[test]
fn config_sign_takes_a_signer() {
    let Ok(Command::Config(Config::Sign { signer, yes, .. })) =
        parse(&["config", "sign", "--yes", "--signer", "me.signer.pki"])
    else {
        panic!("sign");
    };
    assert!(yes);
    assert_eq!(signer.file, Some(PathBuf::from("me.signer.pki")));
    let Ok(Command::Config(Config::Sign { all, .. })) = parse(&["config", "sign", "--all"]) else {
        panic!("sign --all");
    };
    assert!(all);
}

#[test]
fn a_drill_starts_from_a_file_and_stops_as_revert_does() {
    assert_eq!(
        parse(&["drill", "start", "--seed", "7", "names.yaml"]).unwrap(),
        Command::Drill(Drill::Start {
            node: local(),
            signer: signer(),
            seed: Some(7),
            drill: PathBuf::from("names.yaml"),
        })
    );
    assert!(parse(&["drill", "start"]).is_err());
    assert!(parse(&["drill", "start", "--seed", "x", "names.yaml"]).is_err());
    assert_eq!(
        parse(&["drill", "stop", "--yes"]).unwrap(),
        Command::Drill(Drill::Stop {
            node: local(),
            signer: signer(),
            yes: true,
        })
    );
}

#[test]
fn config_diff_takes_up_to_two_changes() {
    assert_eq!(
        parse(&["config", "diff"]).unwrap(),
        Command::Config(Config::Diff {
            node: local(),
            from: None,
            to: None
        })
    );
    assert_eq!(
        parse(&["config", "diff", "41", "44"]).unwrap(),
        Command::Config(Config::Diff {
            node: local(),
            from: Some(41),
            to: Some(44)
        })
    );
    assert!(parse(&["config", "diff", "x"]).is_err());
    assert_eq!(
        parse(&["config", "revert", "--yes", "41"]).unwrap(),
        Command::Config(Config::Revert {
            node: local(),
            signer: signer(),
            yes: true,
            change: Some(41)
        })
    );
    assert!(parse(&["config", "diff", "1", "2", "3"]).is_err());
}

#[test]
fn completion_names_a_shell_or_takes_the_login_one() {
    assert_eq!(
        parse(&["completion", "install"]).unwrap(),
        Command::Completion(Completion::Install { shell: None })
    );
    assert_eq!(
        parse(&["completion", "remove", "fish"]).unwrap(),
        Command::Completion(Completion::Remove {
            shell: Some(completion::Shell::Fish)
        })
    );
    assert!(parse(&["completion", "install", "tcsh"]).is_err());
}

#[test]
fn bad_command_lines_are_refused() {
    for bad in [
        &["console", "/type"][..],
        &["console", "namespace/"],
        &["console", ""],
        &["console", "a/b", "c/d"],
        &["console", "network/network.Link.v1.configuration"],
        &["get", "network/network.Link.v1.configuration"],
        &["console", "--node"],
        &["reboot"],
        &["release", "stamp"],
        &["stamp", "a.efi"],
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
    // With no command, clap says what there is.
    assert!(parse(&[]).is_err());
}

/// A project's ceremony, its maintainer's, in a folder of its own for
/// a test called `name`.
fn maintainer(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        concat!(env!("CLI"), "-maintainer-{}-{}"),
        name,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    host::ceremony::Ceremony::new(&dir)
        .make_project(None)
        .unwrap();
    dir
}

/// An empty home for a test called `name`.
fn empty_home(name: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!(
        concat!(env!("CLI"), "-home-{}-{}"),
        name,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&home);
    home
}

/// Serves the files in `folder` over HTTP on this computer, as a web
/// server serves a published folder: its address.
fn serve(folder: PathBuf) -> String {
    use std::io::{BufRead, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/public", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = std::io::BufReader::new(&stream);
            let mut request = String::new();
            let _ = reader.read_line(&mut request);
            let path = request.split_whitespace().nth(1).unwrap_or("/");
            let name = path.trim_start_matches("/public/");
            let response = match std::fs::read(folder.join(name)) {
                Ok(body) if !name.contains('/') => {
                    let mut response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .into_bytes();
                    response.extend(body);
                    response
                }
                _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_vec(),
            };
            let _ = (&stream).write_all(&response);
        }
    });
    address
}

#[test]
fn a_project_is_filed_from_a_web_address_into_an_empty_home() {
    let dir = maintainer("web");
    let home = empty_home("web");
    let address = serve(dir.join("public"));
    let published = published(&address, &home).unwrap();
    let root = host::ceremony::Ceremony::new(&dir).release_root().unwrap();
    assert_eq!(Some(published.root.clone()), host::project::hash(&root));
    let folder = home.join("project");
    let said = file_project(&folder, &published, &published.root, false).unwrap();
    assert!(said.contains(&published.root), "{said}");
    assert!(host::ceremony::Ceremony::new(&folder).exists());
    // Nothing downloaded is left.
    assert!(!home.join(".downloads").exists());
    // From the folder itself, the same.
    let again = identity::published(&dir.display().to_string(), &home).unwrap();
    assert_eq!(again.root, published.root);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_wrong_root_is_refused_and_nothing_is_filed() {
    let dir = maintainer("wrong");
    let home = empty_home("wrong");
    let published = published(&dir.display().to_string(), &home).unwrap();
    let wrong = given_root(&format!("sha256:{}", "00".repeat(32))).unwrap();
    let err = file_project(&home.join("project"), &published, &wrong, true).unwrap_err();
    // Both hashes named.
    assert!(
        err.contains(&wrong) && err.contains(&published.root),
        "{err}"
    );
    assert!(!home.exists());
    // A hash written as fingerprints list it is the same hash.
    assert_eq!(
        given_root(&published.root.to_uppercase().replace("SHA256:", "sha256:")).unwrap(),
        published.root
    );
    assert!(given_root("sha256:abc").is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn another_project_is_replaced_only_when_asked_and_a_projects_own_never() {
    let first = maintainer("first");
    let second = maintainer("second");
    let home = empty_home("another");
    let folder = home.join("project");
    let one = published(&first.display().to_string(), &home).unwrap();
    let two = published(&second.display().to_string(), &home).unwrap();
    file_project(&folder, &one, &one.root, false).unwrap();
    // The same again: its certificates as published now.
    let said = file_project(&folder, &one, &one.root, false).unwrap();
    assert!(said.contains("the same project"), "{said}");
    let err = file_project(&folder, &two, &two.root, false).unwrap_err();
    assert!(err.contains(&one.root) && err.contains(&two.root), "{err}");
    let said = file_project(&folder, &two, &two.root, true).unwrap();
    assert!(said.contains(&one.root), "{said}");
    // A maintainer's own folder, its keys there: refused, replace or not.
    for replace in [false, true] {
        let err = file_project(&first, &two, &two.root, replace).unwrap_err();
        assert!(err.contains("a project's own"), "{err}");
    }
    assert!(first.join("private/project-root.key").exists());
    // A folder that holds something else: only with replace.
    let other = home.join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("notes"), "mine").unwrap();
    let err = file_project(&other, &one, &one.root, false).unwrap_err();
    assert!(err.contains("isn't a project"), "{err}");
    assert!(other.join("notes").exists());
    file_project(&other, &one, &one.root, true).unwrap();
    assert!(!other.join("notes").exists());
    for dir in [first, second, home] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A generic boot image: a PE file for arm64, with a section of text
/// and nothing in it to pin.
fn generic_image() -> Vec<u8> {
    let text = b"a boot image for a test, nothing in it".to_vec();
    let mut pe = vec![0u8; 0x200];
    pe[..2].copy_from_slice(b"MZ");
    pe[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    pe[0x40..0x44].copy_from_slice(b"PE\0\0");
    pe[0x44..0x46].copy_from_slice(&0xaa64u16.to_le_bytes());
    pe[0x46..0x48].copy_from_slice(&1u16.to_le_bytes());
    pe[0x54..0x56].copy_from_slice(&240u16.to_le_bytes());
    let optional = 0x58;
    pe[optional + 60..optional + 64].copy_from_slice(&0x200u32.to_le_bytes());
    let section = optional + 240;
    pe[section + 16..section + 20].copy_from_slice(&(text.len() as u32).to_le_bytes());
    pe[section + 20..section + 24].copy_from_slice(&0x200u32.to_le_bytes());
    pe.extend(text);
    pe
}

/// Set in the process this test runs itself in, with a home of its own.
const CHILD: &str = concat!(env!("CLI_VARIABLE"), "_TEST_PROJECT_ADD_CHILD");

#[test]
fn after_add_an_organization_is_founded_with_no_project_flag_and_takes_its_releases() {
    let name =
        "tests::after_add_an_organization_is_founded_with_no_project_flag_and_takes_its_releases";
    let Ok(maintainer_dir) = std::env::var(CHILD) else {
        // In a process of its own, so its home is its own: the home is
        // read from the environment.
        let dir = maintainer("after");
        let home = empty_home("after");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture", "--test-threads", "1"])
            .env(CHILD, &dir)
            .env(concat!(env!("CLI_VARIABLE"), "_HOME"), &home)
            .env_remove(concat!(env!("CLI_VARIABLE"), "_ORGANIZATION"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{said}");
        assert!(said.contains("1 passed"), "{said}");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&home);
        return;
    };
    let maintainer_dir = PathBuf::from(maintainer_dir);
    let maintainer = host::ceremony::Ceremony::new(&maintainer_dir);
    // A release the project built and signed.
    let release = host::stamp::release(
        &maintainer,
        generic_image(),
        "qemu",
        "v0.1.0",
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let distribution = env!("DISTRIBUTION").to_lowercase().replace(' ', "-");
    let file = maintainer_dir.join(format!("{distribution}-qemu-v0.1.0-arm64.tar"));
    host::stamp::write_release(&file, &release).unwrap();
    let file = file.display().to_string();
    // Before: no project here, so neither is founded nor filed.
    assert!(ceremony(&home::home().join("organizations/early"), false, None).is_err());
    assert!(add_releases(std::slice::from_ref(&file)).is_err());
    let published = published(&maintainer_dir.display().to_string(), &home::home()).unwrap();
    file_project(&home::project(), &published, &published.root, false).unwrap();
    // No --project: the home's.
    let acme = home::founding(Some("acme")).unwrap();
    ceremony(&acme, false, None).unwrap();
    assert_eq!(
        host::ceremony::Ceremony::new(&acme).read("project-root"),
        maintainer.read("project-root")
    );
    add_releases(std::slice::from_ref(&file)).unwrap();
    assert!(
        home::releases()
            .join(format!("{distribution}-qemu-v0.1.0-arm64.tar"))
            .exists()
    );
}

#[test]
fn search_accepts_combined_filters_and_limits_the_page() {
    let Ok(Command::Search(q)) = parse(&[
        "search", "soil", "--scope", "history", "--field", "note", "--change", "5",
    ]) else {
        panic!("search")
    };
    assert_eq!(q.change, Some(5));
    assert_eq!(q.text.as_deref(), Some("soil"));
    assert!(parse(&["search", "--limit", "129"]).is_err());
}
