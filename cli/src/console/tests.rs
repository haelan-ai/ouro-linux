// SPDX-License-Identifier: MPL-2.0

use std::{
    net::TcpListener,
    os::unix::net::UnixListener,
    path::PathBuf,
    process,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc::Receiver,
    },
};

use config::schema::{Field, Shape};
use store::{Condition, Key, Phase, Record, Store, client::Client, server};
use view::{LIT, Row, parse_key, spec};

use super::*;

const NAMESPACE: &str = "fixture";
/// The tabs, at the start of the foot.
const FOOT: &str = " 1 Node   2 Records   3 Logs   4 Kernel   5 Focus    ";
const TYPE: &str = "fixture.Input.v1";

fn records() -> Collection {
    Collection::of(TYPE)
}

/// The level of the test type's records.
fn typed() -> Level {
    Level::Type(records())
}

/// The test type's record `id`, as the console holds it.
fn row<'a>(console: &'a Console, id: &str) -> &'a Row {
    &console.rows[&Key::of(TYPE, id)]
}

fn record(id: &str, version: u64, spec: &[u8], phase: Phase, finalizers: &[&str]) -> Record {
    Record {
        key: Key::of(TYPE, id),
        version,
        spec: spec.to_vec(),
        phase,
        finalizers: finalizers.iter().map(|name| name.to_string()).collect(),
    }
}

fn console(now: Instant) -> Console {
    let mut console = Console::new("127.0.0.1:50000", typed());
    console.apply(
        Event::Snapshot(vec![
            record("greeting", 4, b"hello", Phase::Active, &["mirror"]),
            record("farewell", 2, b"bye", Phase::Deleting, &["mirror"]),
            record("numbers", 1, &[1, 2, 3], Phase::Active, &[]),
        ]),
        now,
    );
    console
}

fn texts(frame: &[Line]) -> Vec<String> {
    frame
        .iter()
        .map(|line| line.text().trim_end().to_owned())
        .collect()
}

#[test]
fn render_draws_the_table_and_enter_shows_one_record() {
    let now = Instant::now();
    let mut console = console(now);
    console.select(1); // farewell is first in ID order; greeting is next

    let rule = "─".repeat(72);
    assert_eq!(
        texts(&console.render(72, 12, now)),
        [
            "node  127.0.0.1:50000  connected",
            "fixture / Input v1                                             3 records",
            &rule,
            "  ID         DESIRED         OBSERVED",
            "  farewell   deleting  bye   —",
            "▸ greeting   hello           —",
            "  numbers    01 02 03        —",
            "",
            "",
            "",
            &rule,
            &format!(
                "{FOOT}↑↓ move  Enter open  Esc back  / search  F focus │ b boot chain  c capture │ R reboot  S shut down │ q quit"
            ),
        ]
    );

    console.open();
    assert_eq!(
        texts(&console.render(72, 12, now)),
        [
            "node  127.0.0.1:50000  connected",
            "fixture / Input v1 / greeting",
            &rule,
            "desired      version 4     active     held by mirror",
            "             hello",
            "observed     none yet",
            "",
            "",
            "",
            "",
            &rule,
            &format!(
                "{FOOT}Esc back  F focus │ b boot chain  c capture │ R reboot  S shut down │ q quit"
            ),
        ]
    );
    console.back();
    assert_eq!(console.current(), Some("greeting"));
}

#[test]
fn render_says_when_the_window_is_too_small() {
    let now = Instant::now();
    assert_eq!(
        texts(&console(now).render(80, 5, now)),
        ["window too small"]
    );
}

#[test]
fn render_scrolls_to_keep_the_selection_in_view() {
    let now = Instant::now();
    let mut console = Console::new("socket", typed());
    let many = (0..20)
        .map(|n| record(&format!("r{n:02}"), 1, b"x", Phase::Active, &[]))
        .collect();
    console.apply(Event::Snapshot(many), now);
    console.select(15);

    let frame = texts(&console.render(60, 20, now));
    let table: Vec<&String> = frame
        .iter()
        .filter(|line| line.contains("   x   "))
        .collect();
    assert_eq!(table.last().unwrap().split_whitespace().nth(1), Some("r15"));
    assert!(table.last().unwrap().starts_with('▸'));
}

#[test]
fn spec_is_text_when_printable_and_hex_when_not() {
    assert_eq!(spec(b"hello"), ["hello"]);
    assert_eq!(
        spec(b"carrier: 1\nmtu: 1500\n"),
        ["carrier: 1", "mtu: 1500"]
    );
    assert_eq!(spec(&[1, 2, 255]), ["01 02 ff"]);
    assert_eq!(spec(b"tab\there"), ["74 61 62 09 68 65 72 65"]);
    assert_eq!(spec(b"name: eth0\nup: true\n"), ["name: eth0", "up: true"]);
    assert_eq!(spec(b""), [""]);
}

#[test]
fn a_record_shows_what_is_desired_beside_what_is_observed() {
    let now = Instant::now();
    let link = Collection::of("network.Link.v1");
    let mut console = Console::new("socket", Level::Type(link));
    let at = |r#type: &str, id: &str, spec: &[u8]| Record {
        key: Key::new("network", r#type, id),
        version: 1,
        spec: spec.to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    console.apply(
        Event::Snapshot(vec![
            at(
                "network.Link.v1.configuration.schema",
                config::ONLY,
                b"class: intent\n",
            ),
            at(
                "network.Link.v1.state.schema",
                config::ONLY,
                b"class: state\n",
            ),
            at(
                "network.Link.v1.configuration",
                "eth0",
                b"name: eth0\nup: true",
            ),
            at(
                "network.Link.v1.state",
                "eth0",
                b"carrier: 1\nmtu: 1500\nup: 1\n",
            ),
            at("network.Link.v1.state", "lo", b"up: 1\n"),
        ]),
        now,
    );

    let frame = texts(&console.render(80, 18, now));
    assert_eq!(
        frame[3..6],
        [
            "  ID     DESIRED                OBSERVED",
            "▸ eth0   name: eth0  up: true   carrier: 1  mtu: 1500  up: 1",
            "  lo     —                      up: 1",
        ]
    );
    console.open();
    let frame = texts(&console.render(80, 18, now));
    assert_eq!(
        frame[1..10],
        [
            "network / Link v1 / eth0",
            &"─".repeat(80),
            "desired      version 1     active",
            "             name: eth0",
            "             up: true",
            "observed     version 1     active",
            "             carrier: 1",
            "             mtu: 1500",
            "             up: 1",
        ]
    );
}

#[test]
fn a_change_lights_its_row_for_a_second() {
    let start = Instant::now();
    let mut console = console(start);
    let lit = |console: &Console, at: Instant| -> Vec<String> {
        console
            .render(72, 14, at)
            .into_iter()
            .filter(|line| line.is_lit())
            .map(|line| line.text().split_whitespace().next().unwrap().to_owned())
            .collect()
    };

    assert!(
        lit(&console, start).is_empty(),
        "the first snapshot lights nothing"
    );

    console.apply(
        Event::Updated(record("numbers", 2, b"four", Phase::Active, &[])),
        start,
    );
    assert_eq!(lit(&console, start), ["numbers"]);
    assert!(lit(&console, start + LIT).is_empty());
}

#[test]
fn a_snapshot_after_a_reconnect_lights_what_changed_meanwhile() {
    let start = Instant::now();
    let mut console = console(start);
    console.connection = Connection::Reconnecting("gone".to_owned());
    console.apply(
        Event::Snapshot(vec![
            record("greeting", 5, b"hi", Phase::Active, &[]),
            record("numbers", 1, &[1, 2, 3], Phase::Active, &[]),
        ]),
        start,
    );

    assert_eq!(console.connection, Connection::Connected);
    let lit: Vec<bool> = ["greeting", "numbers"]
        .iter()
        .map(|id| row(&console, id).changed.is_some())
        .collect();
    assert_eq!(lit, [true, false]);
}

#[test]
fn a_late_quote_cannot_change_the_reconnected_consoles_badge() {
    let mut console = Console::new("garden:50000", Level::Store);
    let old = console.ask_for_quote();
    let now = Instant::now();
    console.connected(Connection::Reconnecting("closed".into()), now);
    console.attested(&old, Err("late".into()));
    assert!(console.trust.is_none());
    console.connected(Connection::Connected, now);
    let current = console.ask_for_quote();
    console.attested(&old, Err("late".into()));
    assert!(matches!(console.trust, Some(Badge::Asking)));
    console.attested(&current, Err("current".into()));
    assert!(matches!(console.trust, Some(Badge::Failed(why)) if why == "current"));
}

#[test]
fn the_selection_follows_its_record_and_moves_on_when_it_goes() {
    let now = Instant::now();
    let mut console = console(now);
    assert_eq!(console.current(), Some("farewell"));

    console.select(-5);
    assert_eq!(console.current(), Some("farewell"));
    console.select(5);
    assert_eq!(console.current(), Some("numbers"));

    console.select(-1);
    let greeting = record("greeting", 4, b"hello", Phase::Active, &[]);
    console.apply(Event::Deleted(greeting), now);
    assert_eq!(console.current(), Some("numbers"));

    let numbers = record("numbers", 1, &[1, 2, 3], Phase::Active, &[]);
    console.apply(Event::Deleted(numbers), now);
    assert_eq!(console.current(), Some("farewell"));

    let farewell = record("farewell", 2, b"bye", Phase::Deleting, &[]);
    console.apply(Event::Deleted(farewell), now);
    assert_eq!(console.current(), None);
    console.select(1);
    assert_eq!(console.current(), None);
}

/// A store with two namespaces: network with two types, storage with one.
fn node(now: Instant) -> Console {
    let at = |namespace: &str, r#type: &str, id: &str| Record {
        key: Key::new(namespace, r#type, id),
        version: 1,
        spec: b"up: 1\n".to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    let mut console = Console::new("127.0.0.1:50000", Level::Store);
    console.apply(
        Event::Snapshot(vec![
            at("network", "network.Link.v1.state", "eth0"),
            at("network", "network.Link.v1.state", "lo"),
            at("network", "network.Address.v1.state", "eth0:10.0.2.15/24"),
            at("storage", "storage.Disk.v1.state", "vda"),
        ]),
        now,
    );
    console
}

#[test]
fn the_top_lists_namespaces_and_a_namespace_its_kinds() {
    let now = Instant::now();
    let mut console = node(now);
    let rule = "─".repeat(60);

    assert_eq!(
        texts(&console.render(60, 10, now)),
        [
            "node  127.0.0.1:50000  connected",
            "store                                           2 namespaces",
            &rule,
            "  NAMESPACE   INTENTS   STATE",
            "▸ network           —       3",
            "  storage           —       1",
            "",
            "",
            &rule,
            &format!(
                "{FOOT}↑↓ move  Enter open  / search │ b boot chain  c capture │ R reboot  S shut down │ q quit"
            ),
        ]
    );

    console.open();
    assert_eq!(
        texts(&console.render(60, 14, now))[1..7],
        [
            "network                                              2 kinds",
            &rule,
            "  KIND      VERSION   CLASS   DESIRED   OBSERVED",
            "▸ Address   v1        state         —          1",
            "  Link      v1        state         —          2",
            "",
        ]
    );
}

#[test]
fn open_goes_down_to_a_record_and_back_finds_each_selection() {
    let now = Instant::now();
    let mut console = node(now);
    console.select(1);
    console.open();
    assert_eq!(console.level, Level::Namespace("storage".to_owned()));
    console.open();
    let disks = Collection::of("storage.Disk.v1");
    assert_eq!(console.level, Level::Type(disks.clone()));
    assert_eq!(console.current(), Some("vda"));

    // A record opens on its own, and has nothing below it.
    console.open();
    let vda = Level::Record(disks.clone(), "vda".to_owned());
    assert_eq!(console.level, vda);
    console.open();
    assert_eq!(console.level, vda);

    console.back();
    assert_eq!(console.level, Level::Type(disks));
    console.back();
    console.back();
    assert_eq!(console.level, Level::Store);
    assert_eq!(console.current(), Some("storage"));
    console.back();
    assert_eq!(console.level, Level::Store);
}

#[test]
fn a_change_lights_the_namespace_and_type_it_is_in() {
    let now = Instant::now();
    let mut console = node(now);
    let link = Key::of("network.Link.v1.state", "lo");
    let mut lo = console.rows[&link].record.clone();
    lo.version = 2;
    console.apply(Event::Updated(lo), now);

    let lit = |console: &Console| -> Vec<String> {
        console
            .render(60, 10, now)
            .into_iter()
            .filter(|line| line.is_lit())
            .map(|line| line.text().split_whitespace().nth(1).unwrap().to_owned())
            .collect()
    };
    assert_eq!(lit(&console), ["network"]);
    console.open();
    console.select(1);
    assert_eq!(lit(&console), ["Link"]);
}

/// A store served on a socket of its own, as stored serves one.
fn serve() -> (Arc<Store>, PathBuf) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let socket = std::env::temp_dir().join(format!(
        concat!(env!("CLI"), "-{}-{n}.sock"),
        process::id(),
        n = n
    ));
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let store = Arc::new(Store::new());
    let served = Arc::clone(&store);
    thread::spawn(move || server::serve(served, listener));
    (store, socket)
}

fn next_event(inbox: &Receiver<Message>) -> Event {
    loop {
        match inbox
            .recv_timeout(Duration::from_secs(5))
            .expect("a message")
        {
            Message::Event(event) => return event,
            Message::Connection(Connection::Reconnecting(why)) => panic!("watch failed: {why}"),
            _ => {}
        }
    }
}

#[test]
fn the_console_follows_the_whole_store_over_its_socket() {
    let (store, socket) = serve();
    let writer = store.writer();
    store
        .claim_described(writer, &[records()], "description: a type for the test\n")
        .unwrap();
    let key = Key::of(TYPE, "greeting");
    store
        .create(writer, key.clone(), store::Written::sent(b"hello".to_vec()))
        .unwrap();

    let (messages, inbox) = mpsc::channel();
    let endpoint = Endpoint::Socket(socket);
    thread::spawn(move || watch(&endpoint, &messages));
    let mut console = Console::new("socket", typed());
    let now = Instant::now();

    console.apply(next_event(&inbox), now);
    assert_eq!(console.connection, Connection::Connected);
    assert_eq!(row(&console, "greeting").record.spec, b"hello");

    store
        .update(writer, &key, 1, store::Written::sent(b"hi".to_vec()))
        .unwrap();
    console.apply(next_event(&inbox), now);
    assert_eq!(row(&console, "greeting").record.version, 2);

    // Held by a finalizer, a deleted record stays, in the deleting phase.
    store.add_finalizer(&key, "mirror").unwrap();
    console.apply(next_event(&inbox), now);
    store.delete(writer, &key, 3).unwrap();
    console.apply(next_event(&inbox), now);
    assert_eq!(row(&console, "greeting").record.phase, Phase::Deleting);

    store.remove_finalizer(&key, "mirror").unwrap();
    console.apply(next_event(&inbox), now);
    // Only what the store publishes of the type itself, its schema, stays.
    assert!(
        console
            .rows
            .keys()
            .all(|key| key.r#type.ends_with(".schema"))
    );

    // Any type in any namespace arrives on the same watch.
    let vda = Key::of("storage.Disk.v1.state", "vda");
    store
        .claim_described(
            writer,
            &[vda.collection()],
            "description: a type for the test\n",
        )
        .unwrap();
    store
        .create(
            writer,
            vda.clone(),
            store::Written::sent(b"size: 1\n".to_vec()),
        )
        .unwrap();
    // A claim publishes the type's schema first.
    for _ in 0..3 {
        if console.rows.contains_key(&vda) {
            break;
        }
        console.apply(next_event(&inbox), now);
    }
    assert!(console.rows.contains_key(&vda));
}

#[test]
fn a_missing_store_is_reported_and_tried_again() {
    let socket = std::env::temp_dir().join(format!(
        concat!(env!("CLI"), "-{}-none.sock"),
        process::id()
    ));
    let (messages, inbox) = mpsc::channel();
    let endpoint = Endpoint::Socket(socket);
    thread::spawn(move || watch(&endpoint, &messages));

    for _ in 0..2 {
        match inbox
            .recv_timeout(Duration::from_secs(5))
            .expect("a message")
        {
            Message::Connection(Connection::Reconnecting(_)) => {}
            _ => panic!("expected a failed connection"),
        }
    }
}

#[test]
fn a_connection_that_never_answers_is_given_up_and_tried_again() {
    use std::os::unix::fs::DirBuilderExt;

    // Keep the test's keys private and discard them even if a check fails.
    struct TemporaryHome(PathBuf);
    impl Drop for TemporaryHome {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    // Like QEMU's forward before the machine listens: the connection is
    // accepted, and nothing ever comes back.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    // Opening a connection first reads the caller's credentials. Give
    // this test its own organization so a failure reaches the timeout
    // without requiring any credentials from the person's computer.
    let dir = std::env::temp_dir().join(format!("console-{}-{}", process::id(), address.port()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let home = TemporaryHome(dir);
    let ceremony = host::ceremony::Ceremony::new(&home.0);
    ceremony.make().unwrap();
    let credentials = home.0.join("reader.pki");
    let reader = ceremony.client("reader", &["r"]).unwrap();
    host::organization::write(&credentials, reader.encode().as_bytes(), true).unwrap();
    let endpoint = Endpoint::address(address.to_string(), credentials);
    thread::spawn(move || {
        let held: Vec<_> = listener.incoming().collect();
        drop(held);
    });

    let (messages, inbox) = mpsc::channel();
    thread::spawn(move || watch(&endpoint, &messages));
    match inbox.recv_timeout(SNAPSHOT_TIMEOUT * 3).expect("a message") {
        Message::Connection(Connection::Reconnecting(why)) => assert_eq!(why, "no answer"),
        _ => panic!("expected the connection given up"),
    }
}

#[test]
fn one_kind_is_edited_apart_and_applied_with_the_rest_of_its_namespace() {
    let link = |name: &str| {
        format!(
            "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\n\
             spec:\n  name: {name}\n  up: true\n"
        )
    };
    let hostname = "api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\n\
                    spec:\n  hostname: node1\n";
    let config = format!("{}---\n{hostname}---\n{}", link("eth0"), link("lo"));

    let (kind, others) = split(&config, "network.Hostname.v1.configuration").unwrap();
    assert_eq!(kind, hostname);
    assert_eq!(others, format!("{}---\n{}", link("eth0"), link("lo")));

    let mut edit = Edit {
        level: Level::Type(Collection::of("network.Hostname.v1.configuration")),
        text: kind.replace("node1", "node2"),
        others,
        base: None,
    };
    assert_eq!(
        edit.documents(),
        format!("{}---\n{}---\n{}", link("eth0"), link("lo"), edit.text)
    );

    // Emptied to comments, the kind's documents are removed, and the rest
    // stay.
    edit.text = "# gone\n".to_owned();
    assert_eq!(
        edit.documents(),
        format!("{}---\n{}", link("eth0"), link("lo"))
    );
}

#[test]
fn a_rejected_edit_opens_again_with_the_reasons() {
    let mut console = node(Instant::now());
    console.open();
    let network = Level::Namespace("network".to_owned());
    let edit = Edit {
        level: network.clone(),
        text: "spec:\n  up: banana\n".to_owned(),
        others: String::new(),
        base: None,
    };
    let rejected = Verdict {
        document: "network.Link.v1.configuration/eth0".to_owned(),
        rejection: Some("`up` must be true or false".to_owned()),
    };
    console.applied(edit, Ok((false, vec![rejected])));
    assert_eq!(
        console.status.as_deref(),
        Some("not applied: network.Link.v1.configuration/eth0: `up` must be true or false")
    );

    let draft = console.draft(&network).unwrap().to_owned();
    assert_eq!(
        draft,
        "# not applied: network.Link.v1.configuration/eth0: `up` must be true or false\nspec:\n  up: banana\n"
    );

    let again = Edit {
        level: network.clone(),
        text: draft.replace("banana", "true"),
        others: String::new(),
        base: None,
    };
    console.applied(again, Ok((true, Vec::new())));
    assert_eq!(console.status.as_deref(), Some("applied network config"));
    assert_eq!(console.draft(&network), None);
}

#[test]
fn only_comments_is_nothing_to_apply() {
    assert!(is_empty("# gone\n\n  # still gone\n"));
    assert!(!is_empty("# a comment\nspec:\n  name: eth0\n"));
}

#[test]
fn config_is_loaded_and_applied_through_the_intake_and_judged_by_the_owner() {
    use config::{intake::intake, owner::Owner, yaml::Value};

    let socket = std::env::temp_dir().join(format!(
        concat!(env!("CLI"), "-{}-intake.sock"),
        process::id()
    ));
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let store = Arc::new(Store::new());
    let intake = intake(Arc::clone(&store)).unwrap();
    let served = Arc::clone(&store);
    thread::spawn(move || server::serve_with_intake(served, listener, Some(intake)));

    // The owner of `network`, which accepts a Link only if `up` is true or
    // false.
    let judge = socket.clone();
    thread::spawn(move || {
        let owner = Owner::new(
            &config::schema::Namespace::new("network", "a namespace for the test"),
            &[
                config::schema::Kind::new(
                    "network.Link.v1.configuration",
                    "a kind for the test",
                    &LINK,
                ),
                config::schema::Kind::new(
                    "network.Hostname.v1.configuration",
                    "a kind for the test",
                    &HOSTNAME,
                ),
            ],
        );
        let mut store = Client::connect(&judge).unwrap();
        owner.claim(&mut store).unwrap();
        loop {
            let _ = owner.run(&mut store, |document| {
                if document.kind != "Link" {
                    return Ok(());
                }
                match document.spec.get("up").and_then(Value::as_str) {
                    Some("true" | "false") => Ok(()),
                    _ => Err("`up` must be true or false".to_owned()),
                }
            });
            thread::sleep(Duration::from_millis(5));
        }
    });

    let link = |up: &str| {
        format!(
            "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\n\
             spec:\n  name: eth0\n  up: {up}\n"
        )
    };
    let endpoint = Endpoint::Socket(socket);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !matches!(apply(&endpoint, &link("true"), None), Ok((true, _))) {
        assert!(
            Instant::now() < deadline,
            "the owner never took the first apply"
        );
        thread::sleep(Duration::from_millis(20));
    }
    let loaded = load(&endpoint, Some("network")).unwrap();
    assert!(loaded.contains("name: eth0") && loaded.contains("up: true"));

    let mut console = Console::new("socket", Level::Namespace("network".to_owned()));

    // A bad edit is refused, and nothing changes.
    let network = Level::Namespace("network".to_owned());
    let edit = Edit {
        level: network.clone(),
        text: loaded.replace("up: true", "up: banana"),
        others: String::new(),
        base: None,
    };
    let result = apply(&endpoint, &edit.text, None).map_err(|err| err.to_string());
    console.applied(edit, result);
    let status = console.status.clone().unwrap();
    assert!(
        status.starts_with("not applied: network.Link.v1.configuration/eth0: "),
        "{status}"
    );
    assert_eq!(load(&endpoint, Some("network")).unwrap(), loaded);

    // A good one becomes the config.
    let edit = Edit {
        level: network,
        text: loaded.replace("up: true", "up: false"),
        others: String::new(),
        base: None,
    };
    let result = apply(&endpoint, &edit.text, None).map_err(|err| err.to_string());
    console.applied(edit, result);
    assert_eq!(console.status.as_deref(), Some("applied network config"));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !load(&endpoint, Some("network"))
        .unwrap()
        .contains("up: false")
    {
        assert!(
            Instant::now() < deadline,
            "the owner never wrote the new config"
        );
        thread::sleep(Duration::from_millis(20));
    }

    // An edit made from what was read before that change is refused, and
    // nothing changes.
    let stale = Read {
        namespace: Some("network".to_owned()),
        text: loaded.clone(),
    };
    let (committed, verdicts) = apply(
        &endpoint,
        &loaded.replace("up: true", "up: false"),
        Some(&stale),
    )
    .unwrap();
    assert!(!committed);
    assert!(
        verdicts[0]
            .rejection
            .as_deref()
            .unwrap()
            .contains("made against an older config")
    );
}

#[test]
fn a_type_is_its_kind_and_version() {
    assert_eq!(kind("network.Link.v1.state"), ("Link", "v1"));
    assert_eq!(kind("gpu.example.com.Device.v2"), ("Device", "v2"));
}

static IPV4: config::schema::Check = config::schema::Check {
    format: "ipv4",
    check: |_| Ok(()),
    prefix: config::schema::begins::ipv4,
};

/// Schemas like the network plugin's, cut down.
static LINK: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "The link's name, such as eth0.",
    },
    Field {
        name: "up",
        shape: Shape::Bool,
        required: true,
        description: "Whether the link is up.",
    },
    Field {
        name: "mtu",
        shape: Shape::Integer {
            min: 68,
            max: 65535,
        },
        required: false,
        description: "The largest packet, in bytes.",
    },
]);

static HOSTNAME: Shape = Shape::Map(&[Field {
    name: "hostname",
    shape: Shape::Text,
    required: true,
    description: "The node's hostname.",
}]);

static RESOLVER: Shape = Shape::Map(&[Field {
    name: "nameservers",
    shape: Shape::List(&Shape::Check(&IPV4)),
    required: false,
    description: "The name servers to ask.",
}]);

/// A node with network schemas published and what it observes, at the
/// level of `kind`.
fn schematized(kind: &str) -> Console {
    let at = |r#type: &str, id: &str, spec: String| Record {
        key: Key::new("network", r#type, id),
        version: 1,
        spec: spec.into_bytes(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    let schema = |shape: &Shape| config::yaml::render(&config::schema::render(shape));
    let level = Level::Type(Collection::new("network", kind));
    let mut console = Console::new("socket", level);
    console.apply(
        Event::Snapshot(vec![
            at(
                "network.Link.v1.configuration.schema",
                "default",
                schema(&LINK),
            ),
            at(
                "network.Hostname.v1.configuration.schema",
                "default",
                schema(&HOSTNAME),
            ),
            at(
                "network.Resolver.v1.configuration.schema",
                "default",
                schema(&RESOLVER),
            ),
            at(
                "network.Link.v1.state.schema",
                config::ONLY,
                "class: state\n".into(),
            ),
            at(
                "network.Hostname.v1.state.schema",
                config::ONLY,
                "class: state\n".into(),
            ),
            at(
                "network.Link.v1.state",
                "eth0",
                "up: 1\nmtu: 1500\ncarrier: 1\n".to_owned(),
            ),
            at(
                "network.Hostname.v1.state",
                "default",
                "hostname: node0\n".to_owned(),
            ),
        ]),
        Instant::now(),
    );
    console
}

const START: &str = "# No {kind} is set yet. Fill in its spec and save to apply it,\n\
                     # or quit without saving to leave it. A key left empty stays unset.\n";

fn api(kind: &str) -> String {
    format!(
        "{}api:\n  namespace: network\n  kind: {kind}\n  version: v1\n  facet: configuration\nspec:\n",
        START.replace("{kind}", kind)
    )
}

#[test]
fn a_starter_lists_every_field_the_schema_has() {
    let links = Collection::of("network.Link.v1.configuration");
    assert_eq!(
        schematized("network.Link.v1.configuration").template(&links),
        api("Link") + "  name: eth0\n  up: true\n\n  mtu:\n"
    );

    let hostnames = Collection::of("network.Hostname.v1.configuration");
    assert_eq!(
        schematized("network.Hostname.v1.configuration").template(&hostnames),
        api("Hostname") + "  hostname: node0\n"
    );

    let resolvers = Collection::of("network.Resolver.v1.configuration");
    assert_eq!(
        schematized("network.Resolver.v1.configuration").template(&resolvers),
        api("Resolver") + "  nameservers:\n"
    );
}

/// A `link:` line in a kind's published schema changes no starter.
#[test]
fn a_link_mark_changes_no_starter() {
    static SPEC: Shape = Shape::Map(&[
        Field {
            name: "name",
            shape: Shape::Text,
            required: true,
            description: "any name",
        },
        Field {
            name: "link",
            shape: Shape::Text,
            required: true,
            description: "its link",
        },
    ]);
    static PLAIN: config::schema::Kind =
        config::schema::Kind::new("lab.Address.v1", "an address", &SPEC);
    static MARKED: config::schema::Kind =
        config::schema::Kind::new("lab.Address.v1", "an address", &SPEC)
            .linked(&[("link", "network.Link.v1.state")]);
    let start = |kind: &config::schema::Kind| {
        let text = format!("class: intent\n{}", kind.published());
        let (_, root) = config::yaml::parse(&text)
            .unwrap()
            .into_iter()
            .next()
            .unwrap();
        let Some(config::yaml::Value::List(fields)) = root.get("fields") else {
            panic!("a kind publishes its fields");
        };
        let observed = [("link".to_owned(), "eth0".to_owned())];
        let started = layout(
            fields
                .iter()
                .map(|field| (field, starter(field, Some("a"), &observed, false))),
        );
        (text.contains("link: network.Link.v1.state"), started)
    };
    let (plain, marked) = (start(&PLAIN), start(&MARKED));
    assert!(!plain.0 && marked.0, "the mark is published");
    assert_eq!(plain.1, marked.1);
    assert_eq!(marked.1, "  name: a\n  link: eth0\n");
}

#[test]
fn a_document_shows_the_fields_it_leaves_unset_as_empty_keys() {
    let console = schematized("network.Link.v1.configuration");
    let eth0 = "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\n\
                spec:\n  name: eth0\n  up: true\n";
    let hostname = "api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\n\
                    spec:\n  hostname: node1\n";
    assert_eq!(
        console.with_options(&format!("{eth0}---\n{hostname}")),
        format!("{eth0}\n  mtu:\n---\n{hostname}")
    );
    // The empty keys read back as unset, so saving changes nothing.
    let with = console.with_options(&format!("{eth0}---\n{hostname}"));
    assert_eq!(
        config::parse(&with).unwrap(),
        config::parse(&format!("{eth0}---\n{hostname}")).unwrap()
    );
    // What doesn't read as documents is left alone.
    assert_eq!(console.with_options("spec: [\n"), "spec: [\n");
}

#[test]
fn a_kind_with_only_a_schema_is_listed_but_its_schema_is_no_record() {
    let mut console = schematized("network.Resolver.v1.configuration");
    assert!(console.names().is_empty());
    console.back();
    assert_eq!(
        console.names(),
        [
            "network.Hostname.v1.configuration",
            "network.Link.v1.configuration",
            "network.Resolver.v1.configuration",
            "network.Hostname.v1.state",
            "network.Link.v1.state",
        ]
    );
}

#[test]
fn only_what_has_a_schema_is_edited() {
    let console = schematized("network.Hostname.v1.configuration");
    assert_eq!(console.editable(), Ok(()));
    assert!(
        texts(&console.render(80, 20, Instant::now()))
            .last()
            .unwrap()
            .contains("e edit")
    );

    // Observed state alone is not config.
    let leases = Collection::of("network.Lease.v1");
    let mut console = Console::new("socket", Level::Type(leases));
    console.apply(Event::Snapshot(Vec::new()), Instant::now());
    assert_eq!(
        console.editable(),
        Err("Lease is not config: it is what the node observes".to_owned())
    );
    assert_eq!(
        texts(&console.render(80, 20, Instant::now()))
            .last()
            .unwrap(),
        &format!(
            "{FOOT}↑↓ move  Enter open  Esc back  / search │ b boot chain  c capture │ R reboot  S shut down │ q quit"
        )
    );
    console.back();
    assert_eq!(console.editable(), Err("network has no config".to_owned()));
}

fn condition(namespace: &str, name: &str, status: bool, reason: &str) -> Condition {
    Condition {
        namespace: namespace.to_owned(),
        name: name.to_owned(),
        status,
        reason: reason.to_owned(),
        since: "2026-12-12T04:30:33Z".to_owned(),
        source: Vec::new(),
    }
}

#[test]
fn the_top_line_says_whether_the_node_is_ready() {
    let now = Instant::now();
    let mut console = Console::new("127.0.0.1:50000", Level::Store);
    console.apply(Event::Snapshot(Vec::new()), now);
    assert_eq!(
        texts(&console.render(80, 12, now))[0],
        "node  127.0.0.1:50000  connected"
    );

    let unmet = condition("node", "ready", false, "network/online: no carrier");
    console.apply(Event::Condition(unmet), now);
    let top = texts(&console.render(80, 12, now))[0].clone();
    assert!(top.starts_with("node  127.0.0.1:50000  connected   "));
    assert!(top.ends_with("   not ready: network/online: no carrier"));
    assert_eq!(top.chars().count(), 80);

    console.apply(Event::Condition(condition("node", "ready", true, "")), now);
    assert!(texts(&console.render(80, 12, now))[0].ends_with("  ready"));

    // A condition whose writer is gone is cleared.
    console.apply(Event::Cleared(condition("node", "ready", true, "")), now);
    assert_eq!(
        texts(&console.render(80, 12, now))[0],
        "node  127.0.0.1:50000  connected"
    );
}

#[test]
fn a_namespace_shows_its_conditions_on_its_row_and_at_its_top() {
    let now = Instant::now();
    let mut console = node(now);
    console.apply(
        Event::Condition(condition("network", "online", true, "")),
        now,
    );
    console.apply(
        Event::Condition(condition(
            "network",
            "resolvable",
            false,
            "192.168.1.1 doesn't answer",
        )),
        now,
    );
    console.apply(
        Event::Condition(condition("time", "synchronized", true, "")),
        now,
    );

    let frame = texts(&console.render(80, 12, now));
    assert_eq!(
        frame[3..7],
        [
            "  NAMESPACE   INTENTS   STATE   CONDITIONS",
            "▸ network           —       3   online ✓  resolvable ✗",
            "  storage           —       1",
            "  time              —       —   synchronized ✓",
        ]
    );

    // A namespace says why a condition is false.
    console.open();
    assert!(
        texts(&console.render(80, 12, now))[1]
            .starts_with("network   online ✓  resolvable ✗ 192.168.1.1 doesn't answer")
    );

    // A change of status lights the namespace's row.
    console.back();
    console.apply(
        Event::Condition(condition("network", "online", false, "")),
        now,
    );
    let lit: Vec<bool> = console.render(80, 12, now)[4..7]
        .iter()
        .map(|line| line.is_lit())
        .collect();
    assert_eq!(lit, [true, false, false]);
}

#[test]
fn numbered_ids_such_as_process_ids_go_in_number_order() {
    let processes = Collection::of("kernel.Process.v1");
    let mut console = Console::new("socket", Level::Type(processes));
    let process = |pid: &str| Record {
        key: Key::of("kernel.Process.v1.state", pid),
        version: 1,
        spec: b"command: /bin/init\n".to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    let now = Instant::now();
    console.apply(
        Event::Snapshot(["1", "10", "2", "100", "31"].map(process).to_vec()),
        now,
    );
    assert_eq!(console.names(), ["1", "2", "10", "31", "100"]);

    // Processes are only observed, so there is no desired column or line.
    let frame = texts(&console.render(60, 20, now));
    assert_eq!(
        frame[3..5],
        ["  ID    OBSERVED", "▸ 1     command: /bin/init"]
    );
    assert!(frame.iter().all(|line| !line.starts_with("desired")));

    // When the selected one exits, the next in number order is selected.
    console.select(2);
    assert_eq!(console.current(), Some("10"));
    console.apply(Event::Deleted(process("10")), now);
    assert_eq!(console.current(), Some("31"));
}

#[test]
fn an_expression_shows_with_what_it_expands_to() {
    let at = |namespace: &str, r#type: &str, id: &str, spec: &str| Record {
        key: Key::new(namespace, r#type, id),
        version: 1,
        spec: spec.as_bytes().to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    let hostnames = Collection::of("network.Hostname.v1.configuration");
    let mut console = Console::new("socket", Level::Type(hostnames));
    let now = Instant::now();
    let written = "hostname: node-${storage.Disk.v1.state/vda#serial}";
    console.apply(
        Event::Snapshot(vec![
            at(
                "network",
                "network.Hostname.v1.configuration.schema",
                config::ONLY,
                "class: intent\n",
            ),
            at(
                "network",
                "network.Hostname.v1.configuration",
                "default",
                written,
            ),
        ]),
        now,
    );
    console.open();
    let detail = |console: &Console| texts(&console.render(100, 20, now))[4..6].to_vec();
    assert_eq!(
        detail(&console),
        [
            format!("{:13}{written}", ""),
            format!("{:13}  → not expanded yet", "")
        ]
    );

    let expanded = "api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\n\
                    spec:\n  hostname: node-QM00001\n";
    console.apply(
        // In its owner's namespace, as config keeps it.
        Event::Created(at(
            "network",
            "network.Expanded.v1.state",
            "network.Hostname.v1.configuration",
            expanded,
        )),
        now,
    );
    assert_eq!(detail(&console)[1], format!("{:13}  → node-QM00001", ""));
}

#[test]
fn a_power_action_waits_to_be_confirmed() {
    let now = Instant::now();
    let mut console = node(now);
    console.confirm(Ask::Shutdown);
    assert_eq!(console.confirming, Some(Confirm::Ask(Ask::Shutdown)));
    assert!(
        texts(&console.render(100, 12, now))
            .last()
            .unwrap()
            .ends_with("Shut the node down? y to confirm, any other key to cancel")
    );

    // Power actions are the node's, so they are offered only at the top.
    console.open();
    assert!(
        !texts(&console.render(100, 12, now))
            .last()
            .unwrap()
            .contains("reboot")
    );
}

/// A node where eth0's address was leased by DHCP, which eth0's Link asked
/// for, and lo's address is the kernel's own.
fn sourced() -> Console {
    let at = |r#type: &str, id: &str, spec: &str| Record {
        key: Key::new("network", r#type, id),
        version: 1,
        spec: spec.as_bytes().to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    let addresses = Collection::of("network.Address.v1.state");
    let mut console = Console::new("socket", Level::Type(addresses));
    console.apply(
        Event::Snapshot(vec![
            at(
                "network.Link.v1.configuration.schema",
                config::ONLY,
                "class: intent\n",
            ),
            at(
                "network.Address.v1.state",
                "eth0:10.0.2.15/24",
                "link: eth0\nsource: network.Lease.v1.state/eth0\n",
            ),
            at(
                "network.Address.v1.state",
                "lo:127.0.0.1/8",
                "link: lo\nsource: kernel\n",
            ),
            at(
                "network.Lease.v1.state",
                "eth0",
                "address: 10.0.2.15/24\nsource: network.Link.v1.configuration/eth0\n",
            ),
            at(
                "network.Link.v1.configuration",
                "eth0",
                "name: eth0\nup: true\ndhcp: true",
            ),
        ]),
        Instant::now(),
    );
    console
}

#[test]
fn a_key_reads_back_as_it_displays() {
    assert_eq!(
        parse_key("network.Address.v1.state/eth0:10.0.2.0/24"),
        Some(Key::of("network.Address.v1.state", "eth0:10.0.2.0/24"))
    );
    assert_eq!(
        parse_key("network.Link.v1.configuration"),
        Some(Key::only("network.Link.v1.configuration"))
    );
}

#[test]
fn an_observed_record_is_traced_to_the_config_that_controls_it() {
    let console = sourced();
    let leased = Key::of("network.Address.v1.state", "eth0:10.0.2.15/24");
    assert_eq!(
        console.origin(&leased),
        Origin::Config(
            Key::of("network.Link.v1.configuration", "eth0"),
            vec![leased, Key::of("network.Lease.v1.state", "eth0")],
        )
    );

    let controlled = console.controller().unwrap().unwrap();
    assert_eq!(controlled.name, "Link eth0");

    // The detail says where it comes from.
    let mut console = console;
    console.open();
    let frame = texts(&console.render(100, 20, Instant::now()));
    assert!(frame.contains(&format!("{:13}from Lease eth0 ← Link eth0 (config)", "")));
    // The raw source line gives way to it.
    assert!(frame.iter().all(|line| !line.contains("source:")));
}

#[test]
fn what_the_kernel_made_is_not_config() {
    let mut console = sourced();
    console.select(1);
    assert_eq!(console.current(), Some("lo:127.0.0.1/8"));
    assert_eq!(
        console.controller().unwrap().unwrap_err(),
        "Address lo:127.0.0.1/8 comes from the kernel, so it isn't config"
    );
    console.open();
    assert!(console.controller().unwrap().is_err());
    let frame = texts(&console.render(100, 20, Instant::now()));
    assert!(frame.contains(&format!("{:13}from the kernel", "")));
}

#[test]
fn without_a_source_editing_works_as_before() {
    let console = schematized("network.Hostname.v1.configuration");
    assert!(console.controller().is_none());
}

#[test]
fn one_document_is_split_from_the_rest() {
    let link = |name: &str| {
        format!(
            "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\n\
             spec:\n  name: {name}\n  up: true\n"
        )
    };
    let config = format!("{}---\n{}", link("eth0"), link("lo"));
    assert_eq!(
        split_one(&config, "network.Link.v1.configuration", "eth0").unwrap(),
        (link("eth0"), link("lo"))
    );
}

use crate::terminal::Key as Press;
use crate::trust::Badge;

/// A store with records r00 to r19 of one type, at that type.
fn twenty() -> Console {
    let mut console = Console::new("socket", typed());
    let many = (0..20)
        .map(|n| record(&format!("r{n:02}"), 1, b"x", Phase::Active, &[]))
        .collect();
    console.apply(Event::Snapshot(many), Instant::now());
    console
}

#[test]
fn keys_move_with_the_arrows_and_paging() {
    let mut console = twenty();
    let press = |console: &mut Console, keys: &[Press]| {
        for key in keys {
            assert_eq!(console.press(*key, 5), Action::None);
        }
        console.current().unwrap().to_owned()
    };
    assert_eq!(press(&mut console, &[Press::Down, Press::Down]), "r02");
    assert_eq!(press(&mut console, &[Press::Up]), "r01");
    assert_eq!(press(&mut console, &[Press::End]), "r19");
    assert_eq!(press(&mut console, &[Press::Home]), "r00");
    assert_eq!(press(&mut console, &[Press::PageDown]), "r05");
    assert_eq!(press(&mut console, &[Press::PageUp]), "r00");
    // The letters vim moves with are nothing here.
    assert_eq!(
        press(&mut console, &[Press::Char('j'), Press::Char('G')]),
        "r00"
    );

    // Esc goes back up, and Enter opens.
    press(&mut console, &[Press::Escape]);
    assert_eq!(console.level, Level::Namespace(NAMESPACE.to_owned()));
    press(&mut console, &[Press::Enter]);
    assert_eq!(console.level, typed());
}

#[test]
fn slash_searches_and_n_finds_again() {
    let mut console = twenty();
    for key in "/r1".chars().map(Press::Char).chain([Press::Enter]) {
        assert_eq!(console.press(key, 5), Action::None);
    }
    assert_eq!(console.current(), Some("r10"));
    console.press(Press::Char('n'), 5);
    assert_eq!(console.current(), Some("r11"));
    console.press(Press::Char('N'), 5);
    console.press(Press::Char('N'), 5);
    assert_eq!(console.current(), Some("r19"));

    // While typing, the line shows the search; Esc drops it.
    console.press(Press::Char('/'), 5);
    console.press(Press::Char('x'), 5);
    assert_eq!(
        texts(&console.render(60, 20, Instant::now()))
            .last()
            .unwrap(),
        &format!("{FOOT}   /x▏")
    );
    console.press(Press::Escape, 5);
    assert_eq!(console.current(), Some("r19"));

    for key in "/zz".chars().map(Press::Char).chain([Press::Enter]) {
        console.press(key, 5);
    }
    assert_eq!(console.status.as_deref(), Some("not found: zz"));
}

#[test]
fn keys_ask_for_edits_power_and_quitting() {
    let mut console = twenty();
    assert_eq!(console.press(Press::Char('e'), 5), Action::Edit);
    assert_eq!(console.press(Press::Char('q'), 5), Action::Quit);
    assert_eq!(console.press(Press::Ctrl('c'), 5), Action::Quit);

    assert_eq!(console.press(Press::Char('R'), 5), Action::None);
    assert_eq!(console.press(Press::Char('y'), 5), Action::Ask(Ask::Reboot));
    assert_eq!(console.press(Press::Char('S'), 5), Action::None);
    assert_eq!(console.press(Press::Char('j'), 5), Action::None);
    assert_eq!(console.status.as_deref(), Some("shutdown canceled"));
}

/// A node where DHCP on eth0's Link gave the address and the hostname, and
/// a Hostname can be configured.
fn dhcp() -> Console {
    let at = |r#type: &str, id: &str, spec: &str| Record {
        key: Key::new("network", r#type, id),
        version: 1,
        spec: spec.as_bytes().to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    let schema = |shape: &Shape| config::yaml::render(&config::schema::render(shape));
    let hostnames = Collection::of("network.Hostname.v1.configuration");
    let mut console = Console::new("socket", Level::Type(hostnames));
    let lease = "source: network.Lease.v1.state/eth0\n";
    console.apply(
        Event::Snapshot(vec![
            at(
                "network.Hostname.v1.configuration.schema",
                "default",
                &schema(&HOSTNAME),
            ),
            at(
                "network.Link.v1.configuration.schema",
                "default",
                &schema(&LINK),
            ),
            at(
                "network.Hostname.v1.state",
                "default",
                &format!("hostname: node0\n{lease}"),
            ),
            at(
                "network.Address.v1.state",
                "eth0:10.0.2.15/24",
                &format!("link: eth0\n{lease}"),
            ),
            at(
                "network.Lease.v1.state",
                "eth0",
                "address: 10.0.2.15/24\nsource: network.Link.v1.configuration/eth0\n",
            ),
            at(
                "network.Link.v1.state",
                "eth0",
                "up: 1\nsource: network.Link.v1.configuration/eth0\n",
            ),
            at(
                "network.Link.v1.configuration",
                "eth0",
                "name: eth0\nup: true\ndhcp: true",
            ),
        ]),
        Instant::now(),
    );
    console
}

#[test]
fn a_kind_that_is_config_is_edited_as_itself_and_says_where_it_comes_from_now() {
    let console = dhcp();
    // Hostname is config, so e edits a Hostname, not the Link it came from.
    assert!(console.controller().is_none());
    let hostnames = Collection::of("network.Hostname.v1.configuration");
    assert!(console.template(&hostnames).starts_with(
        "# The Hostname default now comes from Lease eth0 ← Link eth0 (config).\n\
         # Setting it here overrides that.\n"
    ));
}

#[test]
fn changing_what_others_come_from_asks_first_and_names_them() {
    let mut console = dhcp();
    let link = |dhcp: bool| {
        format!(
            "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\n\
             spec:\n  name: eth0\n  up: true\n  dhcp: {dhcp}\n"
        )
    };
    let eth0 = [Key::of("network.Link.v1.configuration", "eth0")];
    assert_eq!(changed(&link(true), &link(true)), []);
    assert_eq!(changed(&link(true), &link(false)), eth0.clone());
    assert_eq!(
        console.affected(&eth0),
        [
            "Address eth0:10.0.2.15/24",
            "Hostname default",
            "Lease eth0"
        ]
    );

    let edit = Edit {
        level: Level::Type(Collection::of("network.Link.v1.configuration")),
        text: link(false),
        others: String::new(),
        base: None,
    };
    console.ask_apply(edit, link(false), &eth0);
    assert_eq!(
        console.status.as_deref(),
        Some(
            "Link eth0 also changes Address eth0:10.0.2.15/24, Hostname default, Lease eth0. \
             y applies, k keeps them as config, any other key cancels"
        )
    );
    // Any other key keeps the edit to open again.
    assert_eq!(console.press(Press::Char('n'), 5), Action::None);
    assert_eq!(
        console.draft(&Level::Type(Collection::of(
            "network.Link.v1.configuration"
        ))),
        Some(link(false).as_str())
    );

    let edit = Edit {
        level: Level::Type(Collection::of("network.Link.v1.configuration")),
        text: link(false),
        others: String::new(),
        base: None,
    };
    console.ask_apply(edit, link(false), &eth0);
    assert!(matches!(
        console.press(Press::Char('y'), 5),
        Action::Apply(_, _)
    ));
}

#[test]
fn an_edit_opens_with_the_rules_its_namespace_keeps_and_they_are_no_kind() {
    let mut console = dhcp();
    let rule = |name: &str, description: &str| Record {
        key: Key::of("network.Rule.v1.definition", name),
        version: 1,
        spec: description.as_bytes().to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    console.apply(
        Event::Created(rule(
            "addressed",
            "some up link other than lo has DHCP or an Address",
        )),
        Instant::now(),
    );
    console.apply(
        Event::Created(rule(
            "routed",
            "a default route comes from DHCP on an up link, or a Route to default",
        )),
        Instant::now(),
    );

    console.back();
    assert!(!console.names().contains(&"network.Rule.v1.definition"));
}

/// A Hostname that reads the lease, and a Resolver that reads the
/// hostname's state: neither comes from Link eth0 by its `source=`, yet
/// both change when eth0's DHCP does, so an edit of eth0 names them.
#[test]
fn an_edit_names_the_documents_whose_expressions_read_what_it_changes() {
    let mut console = dhcp();
    let at = |r#type: &str, id: &str, spec: &str| Record {
        key: Key::new("network", r#type, id),
        version: 1,
        spec: spec.as_bytes().to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    for record in [
        at(
            "network.Resolver.v1.configuration.schema",
            config::ONLY,
            "class: intent\n",
        ),
        at(
            "network.Hostname.v1.configuration",
            "default",
            "hostname: n-${network.Lease.v1.state/eth0#address}",
        ),
        at(
            "network.Hostname.v1.state",
            "default",
            "hostname: n-10.0.2.15/24\nsource: network.Hostname.v1.configuration\n",
        ),
        at(
            "network.Resolver.v1.configuration",
            "default",
            "search:\n  - ${network.Hostname.v1.state#hostname}.test",
        ),
    ] {
        console.apply(Event::Updated(record), Instant::now());
    }
    let eth0 = [Key::of("network.Link.v1.configuration", "eth0")];
    assert_eq!(
        console.affected(&eth0),
        [
            "Address eth0:10.0.2.15/24",
            "Hostname default",
            "Lease eth0",
            "Resolver default"
        ]
    );
    // What reads nothing that changes is left out.
    let other = [Key::of("network.Link.v1.configuration", "eth1")];
    assert_eq!(console.affected(&other), Vec::<String>::new());
}

/// Observed things, each with a cause, and documents, each reading some of
/// them, drawn at random; one document is edited.
#[derive(Clone, Debug)]
struct Graph {
    /// Each observed thing's cause: `None` for the kernel, or an index
    /// into `things` (a missing one past the end) or, past that, into
    /// `documents`.
    causes: Vec<Option<usize>>,
    /// The things each document reads.
    reads: Vec<Vec<usize>>,
    edited: usize,
}

impl harness::Case for Graph {
    fn shrink(&self) -> Vec<Self> {
        let mut smaller = Vec::new();
        for at in 0..self.causes.len() {
            if self.causes[at].is_some() {
                let mut graph = self.clone();
                graph.causes[at] = None;
                smaller.push(graph);
            }
        }
        for (document, reads) in self.reads.iter().enumerate() {
            for at in 0..reads.len() {
                let mut graph = self.clone();
                graph.reads[document].remove(at);
                smaller.push(graph);
            }
        }
        smaller
    }

    fn show(&self) -> String {
        format!("{self:?}")
    }
}

const THINGS: usize = 6;

fn graph(rng: &mut harness::rng::Rng) -> Graph {
    let documents = 1 + rng.below(4);
    // Causes reach things, a missing thing (THINGS), or documents; loops
    // come up too.
    let causes = (0..THINGS)
        .map(|_| (!rng.one_in(4)).then(|| rng.below(THINGS + 1 + documents)))
        .collect();
    let reads = (0..documents)
        .map(|_| (0..rng.below(3)).map(|_| rng.below(THINGS)).collect())
        .collect();
    Graph {
        causes,
        reads,
        edited: rng.below(documents),
    }
}

impl Graph {
    fn thing(at: usize) -> Key {
        Key::of("test.Thing.v1.state", &format!("t{at}"))
    }

    fn document(at: usize) -> Key {
        Key::of("test.Doc.v1", &format!("d{at}"))
    }

    /// The graph as a store holds it.
    fn records(&self) -> Vec<Record> {
        let at = |key: Key, spec: String| Record {
            key,
            version: 1,
            spec: spec.into_bytes(),
            phase: Phase::Active,
            finalizers: Vec::new(),
        };
        let mut records: Vec<Record> = self
            .causes
            .iter()
            .enumerate()
            .map(|(n, cause)| {
                let source = match cause {
                    None => "kernel".to_owned(),
                    Some(c) if *c <= THINGS => Self::thing(*c).to_string(),
                    Some(c) => Self::document(c - THINGS - 1).to_string(),
                };
                at(Self::thing(n), format!("source: {source}\n"))
            })
            .collect();
        for (n, reads) in self.reads.iter().enumerate() {
            let values: String = reads
                .iter()
                .map(|t| format!("  - ${{test.Thing.v1.state/t{t}#f}}\n"))
                .collect();
            let spec = if values.is_empty() {
                format!("name: d{n}\n")
            } else {
                format!("name: d{n}\nvalues:\n{values}")
            };
            records.push(at(Self::document(n), spec));
        }
        records
    }

    /// What the edit changes, worked out on the graph itself: everything
    /// with a way to the edited document, a thing through its cause and a
    /// document through what it reads.
    fn changes(&self) -> Vec<String> {
        // Node n: a thing below THINGS, a document at THINGS + 1 + d.
        let documents = self.reads.len();
        let edited = THINGS + 1 + self.edited;
        let next = |node: usize| -> Vec<usize> {
            if node < THINGS {
                self.causes[node].into_iter().collect()
            } else if node > THINGS {
                self.reads[node - THINGS - 1].clone()
            } else {
                Vec::new()
            }
        };
        let reaches = |start: usize| {
            let mut seen = BTreeSet::new();
            let mut stack = vec![start];
            while let Some(node) = stack.pop() {
                if node == edited {
                    return true;
                }
                if seen.insert(node) {
                    stack.extend(next(node));
                }
            }
            false
        };
        let mut names = BTreeSet::new();
        for thing in 0..THINGS {
            if reaches(thing) {
                names.insert(format!("Thing t{thing}"));
            }
        }
        for document in 0..documents {
            if document != self.edited && reaches(THINGS + 1 + document) {
                names.insert(format!("Doc d{document}"));
            }
        }
        names.into_iter().collect()
    }
}

/// The edit warning against a model of causes and reads drawn at random:
/// it names exactly what has a way back to the edited document.
#[test]
fn an_edit_names_exactly_what_comes_from_it() {
    harness::property("an edit names what comes from it", graph, |graph| {
        let mut console = Console::new("socket", Level::Type(Collection::of("test.Doc.v1")));
        console.apply(Event::Snapshot(graph.records()), Instant::now());
        let named = console.affected(&[Graph::document(graph.edited)]);
        let expected = graph.changes();
        if named == expected {
            Ok(())
        } else {
            Err(format!("named {named:?}, but {expected:?} change"))
        }
    });
}

#[test]
fn a_refused_edit_is_marked_at_the_field_and_opens_again() {
    let hostname = "api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\n\
                    spec:\n  hostname: node0.0\n";
    let why = "spec.hostname: node0.0 is not a host name";
    let marked = mark(
        hostname,
        &[(
            "network.Hostname.v1.configuration".to_owned(),
            why.to_owned(),
        )],
    );
    assert_eq!(
        marked,
        "api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\n\
         spec:\n  hostname: node0.0  # ✗ node0.0 is not a host name\n"
    );
    // The mark is a comment, so the document reads the same.
    assert_eq!(
        config::parse(&marked).unwrap(),
        config::parse(hostname).unwrap()
    );
    // A second refusal replaces the first mark.
    assert_eq!(
        mark(
            &marked,
            &[(
                "network.Hostname.v1.configuration".to_owned(),
                why.to_owned()
            )]
        ),
        marked
    );
    // A reason that names no field goes on top.
    assert!(
        mark(
            hostname,
            &[(
                "network.Hostname.v1.configuration".to_owned(),
                "network requires routed".to_owned()
            )]
        )
        .starts_with("# not applied: network.Hostname.v1.configuration: network requires routed\n")
    );

    let mut console = schematized("network.Hostname.v1.configuration");
    let level = console.level.clone();
    let edit = Edit {
        level: level.clone(),
        text: hostname.to_owned(),
        others: String::new(),
        base: None,
    };
    let refused = Verdict {
        document: "network.Hostname.v1.configuration".to_owned(),
        rejection: Some(why.to_owned()),
    };
    console.applied(edit, Ok((false, vec![refused])));
    assert_eq!(console.reopen, Some(level.clone()));
    assert_eq!(console.draft(&level), Some(marked.as_str()));
}

#[test]
fn a_record_lists_the_fields_its_kind_takes() {
    let mut console = schematized("network.Link.v1");
    assert!(console.editable().is_err());
    console.open();
    let frame = texts(&console.render(100, 24, Instant::now()));
    let at = frame
        .iter()
        .position(|line| line.starts_with("fields"))
        .unwrap();
    assert_eq!(
        frame[at..at + 3],
        [
            "fields       name   required · The link's name, such as eth0",
            "             up     required · true or false · Whether the link is up",
            "             mtu    optional · 68 to 65535 · The largest packet, in bytes",
        ]
    );
}

static ADDRESS: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "any name for the address",
    },
    Field {
        name: "link",
        shape: Shape::Text,
        required: true,
        description: "the link it goes on",
    },
    Field {
        name: "address",
        shape: Shape::Text,
        required: true,
        description: "the address and its prefix",
    },
]);

static ROUTE: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "any name for the route",
    },
    Field {
        name: "to",
        shape: Shape::Text,
        required: true,
        description: "default, or an address and its prefix",
    },
    Field {
        name: "via",
        shape: Shape::Text,
        required: false,
        description: "the gateway",
    },
]);

/// The DHCP node, with Address and Route schemas, a leased route, and the
/// rule that a node stays reachable.
fn reachable() -> Console {
    let mut console = dhcp();
    let at = |r#type: &str, id: &str, spec: &str| Record {
        key: Key::new("network", r#type, id),
        version: 1,
        spec: spec.as_bytes().to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    let schema = |shape: &Shape| config::yaml::render(&config::schema::render(shape));
    let now = Instant::now();
    for record in [
        at(
            "network.Address.v1.configuration.schema",
            "default",
            &schema(&ADDRESS),
        ),
        at(
            "network.Route.v1.configuration.schema",
            "default",
            &schema(&ROUTE),
        ),
        at(
            "network.Address.v1.state",
            "eth0:10.0.2.15/24",
            "address: 10.0.2.15/24\nlink: eth0\nsource: network.Lease.v1.state/eth0\n",
        ),
        at(
            "network.Route.v1.state",
            "default:10.0.2.2",
            "to: default\nvia: 10.0.2.2\nlink: eth0\nsource: network.Lease.v1.state/eth0\n",
        ),
        at(
            "network.Rule.v1.definition",
            "reachable",
            "description: a link with DHCP, or an Address and a Route to default\n\
             kinds: network.Link.v1.configuration,network.Address.v1.configuration,network.Route.v1.configuration\n",
        ),
    ] {
        console.apply(Event::Created(record), now);
    }
    console
}

fn link(dhcp: bool) -> String {
    format!(
        "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\n\
         spec:\n  name: eth0\n  up: true\n  dhcp: {dhcp}\n"
    )
}

#[test]
fn k_walks_through_keeping_what_an_edit_would_take_away() {
    let mut console = reachable();
    let links = Level::Type(Collection::of("network.Link.v1.configuration"));
    let edit = Edit {
        level: links.clone(),
        text: link(false),
        others: String::new(),
        base: None,
    };
    let eth0 = [Key::of("network.Link.v1.configuration", "eth0")];
    console.asked_before = link(true);
    console.ask_apply(edit, link(false), &eth0);
    assert_eq!(console.press(Press::Char('k'), 5), Action::None);

    let wizard = console.wizard.as_ref().unwrap();
    assert_eq!(wizard.changes, ["Link eth0   dhcp: true → false"]);
    let titles: Vec<&str> = wizard
        .steps
        .iter()
        .map(|step| step.title.as_str())
        .collect();
    assert_eq!(
        titles,
        [
            "Address eth0:10.0.2.15/24",
            "Hostname default",
            "Route default:10.0.2.2"
        ]
    );
    let fields = |at: usize| -> Vec<(String, String)> {
        console.wizard.as_ref().unwrap().steps[at]
            .fields
            .iter()
            .map(|field| (field.key.clone(), field.value.clone()))
            .collect()
    };
    let pairs = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    assert_eq!(
        fields(0),
        pairs(&[
            ("name", "eth0:10.0.2.15-24"),
            ("link", "eth0"),
            ("address", "10.0.2.15/24")
        ])
    );
    assert_eq!(
        fields(2),
        pairs(&[
            ("name", "default:10.0.2.2"),
            ("to", "default"),
            ("via", "10.0.2.2")
        ])
    );
    assert!(wizard.steps[0].why.starts_with("now from Lease eth0"));

    // Through every step to the review, and apply it all at once.
    for _ in 0..3 {
        console.press(Press::Char('n'), 5);
    }
    let Action::Apply(edit, documents) = console.press(Press::Enter, 5) else {
        panic!("expected the batch");
    };
    assert_eq!(edit.level, links);
    let kinds: Vec<String> = config::parse(&documents)
        .unwrap()
        .iter()
        .map(|document| document.kind.clone())
        .collect();
    assert_eq!(kinds, ["Link", "Address", "Hostname", "Route"]);
    assert!(console.wizard.is_none());

    // Refused, it picks up again at the step refused.
    let refused = Verdict {
        document: "network.Route.v1.configuration/default:10.0.2.2".to_owned(),
        rejection: Some("spec.via: 10.0.2.2 isn't on any link".to_owned()),
    };
    console.applied(edit, Ok((false, vec![refused])));
    let wizard = console.wizard.as_ref().unwrap();
    assert_eq!(wizard.at, 2);
    assert_eq!(
        wizard.steps[2].why,
        "refused: spec.via: 10.0.2.2 isn't on any link"
    );
}

#[test]
fn a_broken_rule_walks_through_the_kinds_that_keep_it() {
    let mut console = reachable();
    let links = Level::Type(Collection::of("network.Link.v1.configuration"));
    let edit = Edit {
        level: links.clone(),
        text: link(false),
        others: String::new(),
        base: None,
    };
    let refused = Verdict {
        document: "network.Link.v1.configuration/eth0".to_owned(),
        rejection: Some(
            "network requires reachable: a link with DHCP, or an Address and a Route to default"
                .to_owned(),
        ),
    };
    console.applied(edit, Ok((false, vec![refused])));
    let wizard = console.wizard.as_ref().unwrap();
    let titles: Vec<&str> = wizard
        .steps
        .iter()
        .map(|step| step.title.as_str())
        .collect();
    // What the lease gave, which DHCP off takes away, fills the steps.
    assert_eq!(
        titles,
        ["Address eth0:10.0.2.15/24", "Route default:10.0.2.2"]
    );
    assert!(
        wizard.steps[0]
            .why
            .starts_with("network requires reachable")
    );
    assert!(wizard.steps[0].why.ends_with("from Lease eth0"));
    let fields: Vec<(&str, &str)> = wizard.steps[1]
        .fields
        .iter()
        .map(|field| (field.key.as_str(), field.value.as_str()))
        .collect();
    assert_eq!(
        fields[..2],
        [("name", "default:10.0.2.2"), ("to", "default")]
    );

    // With nothing to carry, a step starts empty.
    let mut console = reachable();
    for (r#type, id) in [
        ("network.Address.v1.state", "eth0:10.0.2.15/24"),
        ("network.Route.v1.state", "default:10.0.2.2"),
    ] {
        let gone = Record {
            key: Key::new("network", r#type, id),
            version: 2,
            spec: Vec::new(),
            phase: Phase::Active,
            finalizers: Vec::new(),
        };
        console.apply(Event::Deleted(gone), Instant::now());
    }
    let edit = Edit {
        level: links,
        text: link(false),
        others: String::new(),
        base: None,
    };
    let refused = Verdict {
        document: "network.Link.v1.configuration/eth0".to_owned(),
        rejection: Some("network requires reachable: a link with DHCP".to_owned()),
    };
    console.applied(edit, Ok((false, vec![refused])));
    let wizard = console.wizard.as_ref().unwrap();
    let titles: Vec<&str> = wizard
        .steps
        .iter()
        .map(|step| step.title.as_str())
        .collect();
    assert_eq!(titles, ["a new Address", "a new Route"]);
    assert!(
        wizard.steps[1]
            .fields
            .iter()
            .all(|field| field.value.is_empty())
    );
}

#[test]
fn a_broken_rule_shows_and_f_walks_through_fixing_it() {
    let mut console = reachable();
    let state = Record {
        key: Key::new("network", &config::rule_state_type("network"), "reachable"),
        version: 1,
        spec: b"holds: false\nwhy: no link has DHCP, an Address or a Route\n\
                source: network.Rule.v1.definition/reachable\n"
            .to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    console.apply(Event::Created(state), Instant::now());
    console.back();
    assert_eq!(console.level, Level::Namespace("network".to_owned()));
    let frame = texts(&console.render(120, 20, Instant::now()));
    assert!(frame[1].contains("reachable ✗ no link has DHCP, an Address or a Route"));
    assert!(frame.last().unwrap().contains("f fix"));

    // e offers the fix first, then opens the YAML.
    assert_eq!(console.press(Press::Char('e'), 5), Action::None);
    assert_eq!(
        console.status.as_deref(),
        Some("network breaks reachable: f fixes it step by step, e again opens the YAML")
    );
    assert_eq!(console.press(Press::Char('e'), 5), Action::Edit);

    assert_eq!(
        console.press(Press::Char('f'), 5),
        Action::Fix("network".to_owned())
    );
    console.fix("network", link(false));
    let wizard = console.wizard.as_ref().unwrap();
    let titles: Vec<&str> = wizard
        .steps
        .iter()
        .map(|step| step.title.as_str())
        .collect();
    assert_eq!(
        titles,
        ["Address eth0:10.0.2.15/24", "Route default:10.0.2.2"]
    );
    // What it applies is the namespace's config with the new documents.
    assert_eq!(wizard.others, link(false));
    assert!(
        wizard
            .finished()
            .starts_with("api:\n  namespace: network\n  kind: Address")
    );
    assert!(wizard.documents().starts_with(&link(false)));
}

#[test]
fn the_trust_badge_gives_way_so_the_top_line_fits() {
    let now = Instant::now();
    let mut console = Console::new("127.0.0.1:50000", Level::Store);
    console.apply(Event::Snapshot(Vec::new()), now);
    console.apply(Event::Condition(condition("node", "ready", true, "")), now);
    console.trust = Some(Badge::Changed("x".repeat(200)));
    let top = &console.render(80, 12, now)[0];
    assert_eq!(top.text().chars().count(), 80);
    assert!(top.text().ends_with("ready") && top.is_lit());
}

#[test]
fn the_nodes_programs_go_by_layer_then_system() {
    let programs = Collection::of("node.Program.v1");
    let mut console = Console::new("socket", Level::Type(programs));
    let at = |r#type: &str, id: &str, spec: &str| Record {
        key: Key::new("node", r#type, id),
        version: 1,
        spec: spec.as_bytes().to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    let now = Instant::now();
    console.apply(
        Event::Snapshot(vec![
            at(
                "node.System.v1.state",
                "storage",
                "layer: machine\nprograms:\n  - devices\n  - volumes\n",
            ),
            at(
                "node.System.v1.state",
                "trust",
                "layer: security\nprograms:\n  - trust\n",
            ),
            at("node.Program.v1.state", "volumes", "state: running\n"),
            at("node.Program.v1.state", "trust", "state: running\n"),
            at("node.Program.v1.state", "devices", "state: running\n"),
        ]),
        now,
    );
    assert_eq!(console.names(), ["trust", "devices", "volumes"]);
    let frame = texts(&console.render(60, 20, now));
    assert_eq!(
        frame[3..7],
        [
            "  LAYER      ID                OBSERVED",
            "▸ security   trust             state: running",
            "  machine    storage/devices   state: running",
            "             storage/volumes   state: running",
        ]
    );
}

#[test]
fn a_state_kind_listed_after_the_intents_can_be_selected() {
    let now = Instant::now();
    let mut console = Console::new("socket", Level::Namespace("network".to_owned()));
    let at = |r#type: &str, id: &str, spec: &str| Record {
        key: Key::new("network", r#type, id),
        version: 1,
        spec: spec.as_bytes().to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    console.apply(
        Event::Snapshot(vec![
            at("network.Link.v1.configuration", "eth0", "name: eth0"),
            at(
                "network.Link.v1.configuration.schema",
                "default",
                "class: intent\ntype: map\n",
            ),
            at("network.Lease.v1.state", "eth0", "address: 10.0.2.15/24\n"),
            at("network.Lease.v1.schema", "default", "class: state\n"),
        ]),
        now,
    );
    // Intents first: Link, then the state kind Lease, out of name order.
    assert_eq!(
        console.names(),
        ["network.Link.v1.configuration", "network.Lease.v1"]
    );
    console.select(1);
    assert_eq!(console.current(), Some("network.Lease.v1"));
    console.open();
    assert_eq!(
        console.level,
        Level::Type(Collection::of("network.Lease.v1"))
    );
}

#[test]
fn a_lost_node_is_greyed_out_under_a_red_line() {
    let now = Instant::now();
    let mut console = Console::new("192.168.1.109:50000", typed());
    console.apply(Event::Snapshot(Vec::new()), now);
    let before = console.render(80, 12, now);
    assert!(before[0].text().contains("connected"));
    console.connected(Connection::Reconnecting("no answer".to_owned()), now);
    console.connected(
        Connection::Reconnecting("the connection closed".to_owned()),
        now + Duration::from_secs(5),
    );
    let lost = console.render(80, 12, now + Duration::from_secs(12));
    // Lost since the first failure, not the latest retry.
    assert!(
        lost[0].text().starts_with(
            "✗ lost 192.168.1.109:50000 12 s ago: the connection closed. Below is what it last said"
        ),
        "{}",
        lost[0].text()
    );
    assert_eq!(lost[0], Line::of(Style::Bad, &lost[0].text()));
    assert_eq!(lost[1], before[1].dimmed());
    // The foot, with its keys, stays as it was.
    assert_eq!(lost.last(), before.last());
    // Back, it reads as the node again.
    console.apply(Event::Snapshot(Vec::new()), now + Duration::from_secs(20));
    assert!(
        console
            .render(80, 12, now)
            .first()
            .unwrap()
            .text()
            .contains("connected")
    );
}

#[test]
fn c_asks_where_then_captures_any_time() {
    let now = Instant::now();
    let mut console = Console::new("192.168.1.109:50000", typed());
    // Even before the node has spoken: it asks where, with a default.
    assert_eq!(console.press(Press::Char('c'), 5), Action::None);
    let asked = console.status.clone().unwrap();
    assert!(asked.starts_with("capture to: "), "{asked}");
    assert!(asked.contains("captures/192.168.1.109-50000-"), "{asked}");
    // Typing changes it; while it's asked, keys are the path's.
    for _ in 0..200 {
        console.press(Press::Backspace, 5);
    }
    for c in "/tmp/eth0.capture".chars() {
        assert_eq!(console.press(Press::Char(c), 5), Action::None);
    }
    assert_eq!(
        console.press(Press::Enter, 5),
        Action::Capture(std::path::PathBuf::from("/tmp/eth0.capture"))
    );
    // Esc leaves it, capturing nothing.
    console.apply(Event::Snapshot(Vec::new()), now);
    console.press(Press::Char('c'), 5);
    assert_eq!(console.press(Press::Escape, 5), Action::None);
    assert_eq!(console.status.as_deref(), Some("nothing captured"));
    // Enter takes the default.
    console.press(Press::Char('c'), 5);
    assert!(
        matches!(console.press(Press::Enter, 5), Action::Capture(path) if path.to_string_lossy().ends_with(".capture"))
    );
}

#[test]
fn a_reboot_the_node_announced_reads_as_expected() {
    let now = Instant::now();
    let mut console = Console::new("192.168.1.75:50000", typed());
    console.apply(Event::Snapshot(Vec::new()), now);
    let answer = Record {
        key: Key::of("boot.Upgrade.v1.result", "1797"),
        version: 2,
        spec: b"phase: rebooting\nslot: b\n".to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    console.apply(Event::Updated(answer), now);
    console.connected(Connection::Reconnecting("no answer".to_owned()), now);
    let top = console
        .render(90, 12, now + Duration::from_secs(8))
        .remove(0);
    assert!(
        top.text().starts_with(
            "◌ 192.168.1.75:50000 is rebooting into slot b, 8 s ago. Below is what it last said"
        ),
        "{}",
        top.text()
    );
    assert_eq!(top, Line::of(Style::Warn, &top.text()));
    // Back on slot b, on trial.
    let slot = Record {
        key: Key::of("boot.Slot.v1.state", "b"),
        version: 1,
        spec: b"booted: true\ncommitted: false\n".to_vec(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    console.apply(Event::Snapshot(vec![slot]), now + Duration::from_secs(42));
    assert_eq!(
        console.status.as_deref(),
        Some("back after 42 s: booted slot b, on trial")
    );
}

/// The guided fix sees a record's fields, a text it keeps among them, and
/// not its cause; a memory's own `acquired` is a field like any.
#[test]
fn the_guided_fix_sees_a_records_fields() {
    let stall = b"time: 1\nwhy: rx stalled\nbefore: |\n  rx_packets=1\nsource: kernel\n";
    assert_eq!(
        super::observed(stall),
        [
            ("time", "1"),
            ("why", "rx stalled"),
            ("before", "rx_packets=1\n")
        ]
        .map(|(n, v)| (n.to_owned(), v.to_owned()))
    );
    let memory = b"kind: semantic\nacquired: taught\nthen: x\n";
    assert_eq!(
        super::observed(memory)[1],
        ("acquired".to_owned(), "taught".to_owned())
    );
}
