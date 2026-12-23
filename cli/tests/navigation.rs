// SPDX-License-Identifier: MPL-2.0

//! Run the installed command shape against a private store. Each invocation
//! opens a fresh connection, just as it does at a shell prompt.

use std::{
    path::Path,
    process::{Command, Output},
    time::Duration,
};
use store::{Collection, Key};

fn invoke(socket: &Path, args: &[&str]) -> Output {
    Command::new(env!(concat!("CARGO_BIN_EXE_", env!("CLI"))))
        .env_clear()
        .env(concat!(env!("CLI_VARIABLE"), "_DEPTH"), "2")
        .arg("navigate")
        .args(args)
        .arg("--node")
        .arg(socket)
        .output()
        .unwrap()
}

fn read(socket: &Path, args: &[&str]) -> String {
    let output = invoke(socket, args);
    assert!(output.status.success(), "{args:?} returned {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn invalid_questions_fail_before_connecting() {
    for args in [
        &["get", "garden/watered"][..],
        &["get", "garden.Bed.v1.state/north", "--after", "unused"],
        &["describe", "garden.Bed.v1.state", "--limit", "1"],
        &["members", "garden/watered"],
        &["why", "garden/watered", "--limit", "0"],
        &["links", "garden/watered", "--limit", "129"],
        &["references", "garden/watered", "--after", "malformed"],
    ] {
        let output = invoke(Path::new("/dev/null/no-socket"), args);
        assert!(!output.status.success(), "{args:?}");
        assert!(output.stdout.is_empty());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(
            !error.is_empty() && !error.contains("no store answered"),
            "{error}"
        );
    }
}

#[test]
fn the_same_statement_is_visible_from_either_end_and_each_page_is_checked() {
    let (mut node, _) = harness::node::start_plugins(
        "navigate",
        vec![],
        &Default::default(),
        Duration::from_secs(1),
    );
    let writer = &mut node.client;
    let socket = &node.socket;
    let valve = "garden.Valve.v1.state/shared";
    let bed = |id: &str| Key::of("garden.Bed.v1.state", id);
    let shared = Key::of("garden.Valve.v1.state", "shared");
    let fields = |text: &str| store::door::read(store::Read::of(text.as_bytes()));
    writer
        .claim_described(
            &[shared.collection()],
            "description: A valve.\nfields:\n  - name: open\n    type: text\n    description: Whether water flows.\n",
        )
        .unwrap();
    writer.create(shared, fields("open: yes\n")).unwrap();
    writer
        .claim_described(
            &[bed("north").collection()],
            "description: A bed.
fields:
  - name: watering
    description: The valve that waters this bed.
    type: text
    link: garden.Valve.v1.state
    relation: member
",
        )
        .unwrap();
    for id in ["north", "south"] {
        writer
            .create(bed(id), fields("watering: shared\n"))
            .unwrap();
    }

    assert!(read(socket, &["get", valve]).contains("open: yes"));
    assert!(read(socket, &["describe", "garden.Bed.v1.state"]).contains("relation: member"));
    let north = "garden.Bed.v1.state/north";
    let forward = read(socket, &["members", north]);
    assert_eq!(forward, read(socket, &["links", north]));
    assert!(forward.contains("[watering · member]"));
    assert!(forward.find(north).unwrap() < forward.find(valve).unwrap());
    assert_eq!(read(socket, &["why", north]), "No visible relationships.\n");

    let first = read(socket, &["references", valve, "--limit", "1"]);
    assert!(first.starts_with(&forward));
    assert!(!first.contains("south"));
    let token = first.split_once("--after ").unwrap().1.trim();
    let next = ["references", valve, "--after", token];
    let second = read(socket, &next);
    assert!(second.contains("garden.Bed.v1.state/south"));
    assert!(!second.contains("--after"));
    writer
        .create(bed("west"), fields("watering: shared\n"))
        .unwrap();
    let stale = invoke(socket, &next);
    assert!(!stale.status.success());
    assert!(stale.stdout.is_empty());

    // A condition can cite a field of the record. The field is separate
    // from the address a person can copy into the next command.
    writer
        .claim_described(
            &[Collection::in_namespace("garden")],
            "description: A garden.\n",
        )
        .unwrap();
    writer
        .describe("garden", "A garden.", &[("watered", "The valve is open.")])
        .unwrap();
    writer
        .set_condition_from(
            "garden",
            "watered",
            true,
            "open",
            &[format!("{valve}#open")],
        )
        .unwrap();
    let evidence = read(socket, &["why", "garden/watered"]);
    assert!(evidence.contains("[source · cause]"));
    assert!(evidence.contains("garden.Valve.v1.state/shared  (field open)"));

    // A published change can still name a setting that is gone.
    let change = Key::of("garden.Change.v1.state", "7");
    writer
        .claim_described(
            &[change.collection()],
            "description: A change.
fields:
  - name: removed
    description: The setting that was removed.
    type: text
    link: document
    relation: change
",
        )
        .unwrap();
    writer
        .create(change, fields("removed: garden.Flow.v1.configuration\n"))
        .unwrap();
    let history = read(
        socket,
        &["history", "document:garden.Flow.v1.configuration"],
    );
    assert!(history.contains("garden.Change.v1.state/7"));
    assert_eq!(
        history,
        read(socket, &["history", "garden.Flow.v1.configuration"])
    );
    std::fs::remove_file(socket).unwrap();
}
