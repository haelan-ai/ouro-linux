// SPDX-License-Identifier: MPL-2.0

//! Run example programs and drills through the public extension
//! interface.

use super::history::newest_change;
use crate::image::Image;
use crate::scenarios::{
    AFTER_BOOT, ORGANIZATION_TIMEOUT, boot_machine_through, over_apid, ready_over_apid,
};
use crate::terminal::{Organization, Tool};
use crate::{Result, TARGET, ceremony, credentials, root, work};
use lab::{has, value, wait_until};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;
use std::{fs, thread};

/// Plugin examples, `examples/plugins/hello`, `facts` and `lookup`, as their READMEs
/// add them to a node, through the cli binary: each built, packed as
/// an extension, stamped into the boot release (accepting what each may
/// do), and sent as an upgrade to a node installed without them; the trial
/// slot commits only once both run. Then hello greets the world, and its
/// example Greeting changes that, while one without `to` is refused; facts
/// reads the inventory its extension carries, and the example hostname
/// reads a fact from it; lookup publishes its intent's description, and
/// the example lookup, applied, is answered with its addresses. Ready
/// needs time from a public server, and lookup a name server: it needs
/// the network.
pub(super) fn plugin_examples(cli: &Path) -> Result {
    let dir = work().join("plugin-examples");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("home"))?;
    let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let ceremony = ceremony::dir().to_string_lossy().into_owned();
    let tool = Tool {
        program: cli.to_owned(),
        home: dir.join("home"),
        endpoint: None,
        organization: Organization::Run,
    };
    // Each extension's folder, as its README makes it: the example's, with
    // the program built into bin/.
    let built = root().join("target").join(TARGET).join("release");
    for name in ["hello", "facts", "lookup"] {
        let from = root().join("examples/plugins").join(name).join(name);
        let to = dir.join(name);
        copy_tree(&from, &to)?;
        fs::create_dir_all(to.join("bin"))?;
        fs::copy(built.join(name), to.join("bin").join(name))?;
        tool.expect(
            &[
                "extension",
                "pack",
                &path(name),
                &path(&format!("{name}.tar")),
            ],
            true,
            "",
        )?;
    }
    let generic = Image::Boot.release(false).to_string_lossy().into_owned();
    tool.expect(
        &[
            "release",
            "stamp",
            "--organization",
            &ceremony,
            &generic,
            &path("base.tar"),
        ],
        true,
        "",
    )?;
    tool.expect(
        &[
            "release",
            "stamp",
            "--organization",
            &ceremony,
            "--yes",
            "--extension",
            &path("hello.tar"),
            "--extension",
            &path("facts.tar"),
            "--extension",
            &path("lookup.tar"),
            &generic,
            &path("with-plugins.tar"),
        ],
        true,
        "",
    )?;
    let signer = work().join("signer.pki").to_string_lossy().into_owned();
    let disk = dir.join("node.img");
    tool.expect(
        &[
            "node",
            "install",
            "--organization",
            &ceremony,
            "--signer",
            &signer,
            &path("base.tar"),
            &disk.to_string_lossy(),
        ],
        true,
        "",
    )?;

    let (done, outcome) = mpsc::channel();
    let mut started = false;
    let booted = boot_machine_through(&disk, ORGANIZATION_TIMEOUT, |_, port| {
        if !started {
            started = true;
            let done = done.clone();
            let tool = Tool {
                endpoint: Some((
                    format!("127.0.0.1:{port}"),
                    credentials::admin_path().to_string_lossy().into_owned(),
                )),
                ..tool.clone()
            };
            let (signer, release) = (signer.clone(), path("with-plugins.tar"));
            thread::spawn(move || {
                let _ = done.send(use_plugins(&tool, port, &signer, &release));
            });
        }
        Ok(())
    });
    match (outcome.recv_timeout(Duration::from_secs(15)), booted) {
        (Ok(Ok(())), Ok(_)) => {}
        (Ok(Err(err)), _) => return Err(err.into()),
        (_, Err(err)) => return Err(err),
        (Err(_), Ok(_)) => {
            return Err(
                concat!("the machine powered off before ", env!("CLI"), " was done").into(),
            );
        }
    }
    println!(
        "xtask: the hello, facts and lookup examples, packed and stamped in, upgraded onto a \
         node and committed; hello greeted as its config said, refused a Greeting without `to`; \
         facts published the inventory, and a hostname read its rack; lookup described its \
         intent and answered one applied, with the addresses and who asked"
    );
    Ok(())
}

/// The drill player, through cli as a person uses it, on a new node of the
/// boot image: a drill starts only on a node marked for practice where
/// every condition holds; it says the way back, keeps its note, plants one
/// change signed by the person without showing it, and returns once the
/// node shows it; `drill stop` puts the config back byte for byte and
/// waits until every condition holds; the same seed plants the same value;
/// fixed by hand, there is nothing to put back; a drill that doesn't take,
/// stopped while it waits, puts the config back; and stop without a note,
/// or with one of another node's change, refuses and says the way by hand.
pub(super) fn drill(cli: &Path) -> Result {
    let dir = work().join("drill");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("home"))?;
    let tool = Tool {
        program: cli.to_owned(),
        home: dir.join("home"),
        endpoint: None,
        organization: Organization::Run,
    };
    let base = dir.join("base.tar").to_string_lossy().into_owned();
    let ceremony = ceremony::dir().to_string_lossy().into_owned();
    let generic = Image::Boot.release(false).to_string_lossy().into_owned();
    tool.expect(
        &[
            "release",
            "stamp",
            "--organization",
            &ceremony,
            &generic,
            &base,
        ],
        true,
        "",
    )?;
    let signer = credentials::signer_path().to_string_lossy().into_owned();
    let disk = dir.join("node.img");
    tool.expect(
        &[
            "node",
            "install",
            "--organization",
            &ceremony,
            "--signer",
            &signer,
            &base,
            &disk.to_string_lossy(),
        ],
        true,
        "",
    )?;
    let (done, outcome) = mpsc::channel();
    let mut started = false;
    let booted = boot_machine_through(&disk, ORGANIZATION_TIMEOUT, |_, port| {
        if !started {
            started = true;
            let done = done.clone();
            let tool = Tool {
                endpoint: Some((
                    format!("127.0.0.1:{port}"),
                    credentials::admin_path().to_string_lossy().into_owned(),
                )),
                ..tool.clone()
            };
            let signer = signer.clone();
            thread::spawn(move || {
                let steps = drill_steps(&tool, port, &signer);
                // Off, so the machine ends either way.
                let _ = over_apid(port, Some(AFTER_BOOT)).map(|mut client| client.shutdown());
                let _ = done.send(steps);
            });
        }
        Ok(())
    });
    match (outcome.recv_timeout(Duration::from_secs(15)), booted) {
        (Ok(Ok(said)), Ok(_)) => {
            println!("xtask: {said}");
            Ok(())
        }
        (Ok(Err(err)), _) => Err(err.into()),
        (_, Err(err)) => Err(err),
        (Err(_), Ok(_)) => Err(concat!(
            "the machine powered off before ",
            env!("CLI"),
            "'s drills were done"
        )
        .into()),
    }
}

/// The drill's steps on the running node at `port`, through `tool`,
/// signing as `signer`.
fn drill_steps(tool: &Tool, port: u16, signer: &str) -> std::result::Result<String, String> {
    ready_over_apid(port)?;
    let mut client = over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string())?;
    let fixtures = root().join("tests/fixtures/drills");
    let names = fixtures.join("names.yaml").to_string_lossy().into_owned();
    let unmoved = fixtures.join("unmoved.yaml");
    let dir = work().join("drill");
    let file = |name: &str, text: &str| -> std::result::Result<String, String> {
        let path = dir.join(name);
        fs::write(&path, text).map_err(|err| format!("{}: {err}", path.display()))?;
        Ok(path.to_string_lossy().into_owned())
    };
    let apply = |path: &str| tool.expect(&["apply", "--signer", signer, path], true, "");
    let start = |seed: &str, succeeds: bool, says: &str| {
        tool.expect(
            &["drill", "start", "--signer", signer, "--seed", seed, &names],
            succeeds,
            says,
        )
    };
    let stop = |succeeds: bool, says: &str| {
        tool.expect(
            &["drill", "stop", "--signer", signer, "--yes"],
            succeeds,
            says,
        )
    };
    // The note, where cli keeps it: by the serial the node answers with.
    let address = format!("127.0.0.1:{port}");
    let serial = host::nodes::answering(&address, &credentials::admin_path())?;
    let note = host::drill::Note::path(
        &tool
            .home
            .join(concat!(".", env!("CLI"), "/organizations/run")),
        &serial,
    );

    // Config of the network's own, so a drill on it has a way back.
    let base = newest_change(&mut client)?;
    apply(&file(
        "hostname.yaml",
        "api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\nspec:\n  hostname: drill\n",
    )?)?;
    every_condition(&mut client)?;
    // The person's own change, and their name as the history writes it.
    let [(first, requester)] = &asked_since(&mut client, base, 1)?[..] else {
        return Err("the Hostname's apply isn't one change in the history".to_owned());
    };
    let (first, requester) = (*first, requester.clone());

    // a. No mark: refused, and nothing changes.
    start("7", false, "isn't marked for practice")?;
    let since = asked_since(&mut client, first, 0)?;
    if !since.is_empty() {
        return Err(format!(
            "a drill refused for no mark changed the history: {since:?}"
        ));
    }
    let practice = |drills: &str| {
        format!(
            "api:\n  namespace: node\n  kind: Practice\n  version: v1\n  facet: configuration\nspec:\n  drills: {drills}\n"
        )
    };
    // The mark's owner holds it to its schema: drills is true or false.
    tool.expect(
        &[
            "apply",
            "--signer",
            signer,
            &file("practice-maybe.yaml", &practice("maybe"))?,
        ],
        false,
        "true or false",
    )?;
    // drills: false is no mark.
    apply(&file("practice-false.yaml", &practice("false"))?)?;
    start("7", false, "isn't marked for practice")?;
    apply(&file("practice.yaml", &practice("true"))?)?;
    every_condition(&mut client)?;

    // b. A condition that doesn't hold: refused.
    let resolver = |nameserver: &str| {
        format!(
            "api:\n  namespace: network\n  kind: Resolver\n  version: v1\n  facet: configuration\nspec:\n  nameservers:\n    - {nameserver}\n"
        )
    };
    let deletion = file(
        "no-resolver.yaml",
        &config::Document::deletion("network.Resolver.v1.configuration")?.to_string(),
    )?;
    apply(&file("silent.yaml", &resolver("10.0.2.99"))?)?;
    wait_until(
        "network/resolvable to stop holding",
        Duration::from_secs(30),
        || condition(&mut client, "network", "resolvable").map(|holds| holds == Some(false)),
    )?;
    start("7", false, "not every condition holds")?;
    apply(&deletion)?;
    every_condition(&mut client)?;

    // c. Started: the way back said, the note kept, one change by the
    // person, never the value, and the trouble shows.
    let before = newest_change(&mut client)?;
    let config_before = client.config(None).map_err(|err| err.to_string())?;
    let (succeeded, said) =
        tool.run(&["drill", "start", "--signer", signer, "--seed", "7", &names])?;
    if !succeeded {
        return Err(format!("the drill didn't start: {said}"));
    }
    let first_plant = planted(&mut client)?;
    let after = match host::drill::Note::read(&note)? {
        // The newest change when the drill started: a mark may have come
        // since the run read it.
        Some(kept) if kept.after >= before => kept.after,
        other => {
            return Err(format!(
                "the note is {other:?}, not the way back to #{before} or later"
            ));
        }
    };
    let way_back = format!("config revert {after}");
    let (Some(back_at), Some(name_at)) = (
        said.find(&way_back),
        said.find("a slip in the test's name servers"),
    ) else {
        return Err(format!(
            "the drill said {said:?}, without its way back or its name"
        ));
    };
    if back_at > name_at
        || !said.contains("The test node stopped resolving names. Find out why.")
        || !said.contains("seed: 7")
        || first_plant.split(',').any(|item| said.contains(item))
    {
        return Err(format!("the drill said {said:?}, planting {first_plant}"));
    }
    let planted_at = match &asked_since(&mut client, after, 1)?[..] {
        [(planted_at, by)] if *by == requester => *planted_at,
        other => {
            return Err(format!(
                "the plant isn't one change by {requester}: {other:?}"
            ));
        }
    };
    if condition(&mut client, "network", "resolvable")? != Some(false) {
        return Err("network/resolvable holds with the drill planted".to_owned());
    }

    // e. Stopped: the config back byte for byte, a new change by the
    // person, every condition holding, the note gone.
    stop(true, "applied: the node records it as a new change")?;
    back_as_before(&mut client, &config_before, &note)?;
    match &asked_since(&mut client, planted_at, 1)?[..] {
        [(_, by)] if *by == requester => {}
        other => {
            return Err(format!(
                "the way back isn't one change by {requester}: {other:?}"
            ));
        }
    }

    // f. The same seed plants the same value.
    start("7", true, "seed: 7")?;
    if planted(&mut client)? != first_plant {
        return Err("the same seed planted another value".to_owned());
    }
    stop(true, "")?;
    back_as_before(&mut client, &config_before, &note)?;

    // g. Fixed by hand with an ordinary change: every condition holds, and
    // stop has nothing to put back.
    start("7", true, "")?;
    apply(&deletion)?;
    every_condition(&mut client)?;
    stop(true, "already")?;
    back_as_before(&mut client, &config_before, &note)?;

    // A drill that doesn't take, stopped while it waits, through the
    // library call the app makes: the config goes back, the note goes.
    let drill =
        host::drill::Drill::read(&fs::read_to_string(&unmoved).map_err(|err| err.to_string())?)?;
    let endpoint = host::endpoint::Endpoint::address(address.clone(), credentials::admin_path());
    let signed = credentials::signer().map_err(|err| err.to_string())?;
    let waiting = std::cell::Cell::new(false);
    let result = drill.start(
        &endpoint,
        Some(&signed),
        7,
        &note,
        &mut |said| {
            if matches!(said, host::drill::Said::Waiting(_)) {
                waiting.set(true);
            }
        },
        &|| waiting.get(),
    );
    if result != Err(host::drill::Refusal::DidNotTake) {
        return Err(format!("a drill stopped while it waited gave {result:?}"));
    }
    back_as_before(&mut client, &config_before, &note)?;

    // No note: refused, with the way by hand.
    stop(false, concat!(env!("CLI"), " config revert CHANGE"))?;
    // Another node's change: refused, and the note goes, since it can
    // never lead back.
    host::drill::Note {
        after: before,
        hash: "0".repeat(64),
        ..Default::default()
    }
    .write(&note)?;
    stop(false, "isn't the one the drill started at")?;
    if note.exists() {
        return Err("a stop refused for another node's change kept the note".to_owned());
    }
    Ok(format!(
        "drills: refused without the mark and with a condition not holding; started with the way back said first, one change by {requester} that never showed its value, and network/resolvable stopped holding; stopped back to the config byte for byte as a new change, every condition holding, the note gone; the same seed planted {first_plant} again; fixed by hand, stop had nothing to put back; a drill that didn't take, stopped while it waited, put the config back; stop refused with no note, and with another node's change, the note gone"
    ))
}

/// Waits until the history is back, then each of its changes: its number
/// and who asked.
pub(super) fn changes(
    client: &mut store::client::Client,
) -> std::result::Result<Vec<(u64, String)>, String> {
    let anchor = store::Key::new("history", "history.Anchor.v1.state", "default");
    wait_until("the history to be back", Duration::from_secs(60), || {
        Ok(client
            .get(&anchor)
            .map_err(|err| err.to_string())?
            .is_some())
    })?;
    let mut changes: Vec<(u64, String)> = client
        .list(&store::Collection::new(
            "history",
            "history.Change.v1.state",
        ))
        .map_err(|err| err.to_string())?
        .iter()
        .filter_map(|record| {
            let spec = String::from_utf8_lossy(&record.spec);
            Some((
                record.key.id.parse().ok()?,
                value(spec, "requester").unwrap_or_default(),
            ))
        })
        .collect();
    changes.sort();
    Ok(changes)
}

/// The changes after `after` that someone asked for, the history's own
/// marks left out, once there are `at_least` (the history records an apply
/// a moment after it takes); with none wanted, after a few seconds, so a
/// change that shouldn't be there has had time to show.
fn asked_since(
    client: &mut store::client::Client,
    after: u64,
    at_least: usize,
) -> std::result::Result<Vec<(u64, String)>, String> {
    let asked =
        |client: &mut store::client::Client| -> std::result::Result<Vec<(u64, String)>, String> {
            Ok(changes(client)?
                .into_iter()
                .filter(|(number, requester)| *number > after && requester != "history")
                .collect())
        };
    if at_least == 0 {
        thread::sleep(Duration::from_secs(5));
        return asked(client);
    }
    wait_until(
        "the history to record the change",
        Duration::from_secs(30),
        || Ok(asked(client)?.len() >= at_least),
    )?;
    asked(client)
}

/// Whether `namespace/name` holds, or `None` where the node has no such
/// condition.
fn condition(
    client: &mut store::client::Client,
    namespace: &str,
    name: &str,
) -> std::result::Result<Option<bool>, String> {
    Ok(client
        .conditions(Some(namespace))
        .map_err(|err| err.to_string())?
        .iter()
        .find(|condition| condition.name == name)
        .map(|condition| condition.status))
}

/// Waits until every condition on the node holds.
fn every_condition(client: &mut store::client::Client) -> std::result::Result<(), String> {
    wait_until("every condition to hold", Duration::from_secs(120), || {
        Ok(client
            .conditions(None)
            .map_err(|err| err.to_string())?
            .iter()
            .all(|condition| condition.status))
    })
}

/// The name servers a drill planted, as the Resolver document names them.
fn planted(client: &mut store::client::Client) -> std::result::Result<String, String> {
    let config = client
        .config(Some("network"))
        .map_err(|err| err.to_string())?;
    config::parse(&config)?
        .into_iter()
        .find(|document| document.kind == "Resolver")
        .and_then(|document| {
            let config::yaml::Value::List(servers) = document.spec.get("nameservers")? else {
                return None;
            };
            Some(
                servers
                    .iter()
                    .filter_map(config::yaml::Value::as_str)
                    .collect::<Vec<_>>()
                    .join(","),
            )
        })
        .ok_or_else(|| format!("no Resolver was planted: the network's config is {config:?}"))
}

/// Checks the config is `before`, byte for byte, every condition holds and
/// the note at `note` is gone.
fn back_as_before(
    client: &mut store::client::Client,
    before: &str,
    note: &Path,
) -> std::result::Result<(), String> {
    let now = client.config(None).map_err(|err| err.to_string())?;
    if now != before {
        return Err(format!("the config is {now:?}, not as it was, {before:?}"));
    }
    every_condition(client)?;
    if note.exists() {
        return Err(format!("the note {} is still there", note.display()));
    }
    Ok(())
}

/// The plugin examples' steps on the running node, through `tool`.
fn use_plugins(
    tool: &Tool,
    port: u16,
    signer: &str,
    release: &str,
) -> std::result::Result<(), String> {
    ready_over_apid(port)?;
    tool.expect(&["stage", release], true, "staged sha256:")?;
    tool.expect(&["upgrade"], true, "slot B committed")?;
    ready_over_apid(port)?;
    let examples = root().join("examples/plugins");
    let file = |path: &str| examples.join(path).to_string_lossy().into_owned();
    let mut client = over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string())?;
    let mut state = |key: store::Key| -> std::result::Result<String, String> {
        Ok(client
            .get(&key)
            .map_err(|err| format!("reading {key}: {err}"))?
            .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
            .unwrap_or_default())
    };
    let greeting = store::Key::new("hello", "hello.Greeting.v1.state", "default");
    wait_until("hello to greet the world", Duration::from_secs(60), || {
        Ok(has(state(greeting.clone())?, "text", "Hello, world!"))
    })?;
    tool.expect(
        &["apply", "--signer", signer, &file("hello/greeting.yaml")],
        true,
        "",
    )?;
    wait_until("hello to greet the world", Duration::from_secs(30), || {
        Ok(has(state(greeting.clone())?, "text", "Hello, world!"))
    })?;
    let nobody = std::env::temp_dir().join(format!("greeting-{port}.yaml"));
    fs::write(
        &nobody,
        "api:\n  namespace: hello\n  kind: Greeting\n  version: v1\nspec:\n",
    )
    .map_err(|err| err.to_string())?;
    tool.expect(
        &["apply", "--signer", signer, &nobody.to_string_lossy()],
        false,
        "to",
    )?;
    // The inventory the extension carries; the second source, an example
    // address, is an error of its own and stops nothing.
    tool.expect(
        &["apply", "--signer", signer, &file("facts/sources.yaml")],
        true,
        "",
    )?;
    let device = store::Key::new("facts", "facts.Device.v1.state", "node-1");
    wait_until("facts to publish node-1", Duration::from_secs(90), || {
        Ok(value(state(device.clone())?, "rack").is_some())
    })?;
    let rack = value(state(device.clone())?, "rack").unwrap_or_default();
    tool.expect(
        &["apply", "--signer", signer, &file("facts/hostname.yaml")],
        true,
        "",
    )?;
    let hostname = store::Key::new("network", "network.Hostname.v1.state", "default");
    wait_until(
        "the hostname to read the rack",
        Duration::from_secs(30),
        || {
            Ok(has(
                state(hostname.clone())?,
                "hostname",
                &format!("node-1-{rack}"),
            ))
        },
    )?;
    // lookup: its intent, described once, and the example applied as it
    // stands, answered with what the name servers gave, naming who asked
    // and the intent that caused it.
    tool.expect(&["get", "lookup.Name.v1.schema"], true, "name")?;
    tool.expect(&["apply", &file("lookup/name.yaml")], true, "")?;
    // The answer itself, the whole record, not the table cli prints.
    let answers = store::Collection::new("lookup", "lookup.Name.v1.state");
    let mut answer = String::new();
    wait_until("lookup to answer", Duration::from_secs(30), || {
        let records = client
            .list(&answers)
            .map_err(|err| format!("listing lookup's answers: {err}"))?;
        answer = records
            .iter()
            .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
            .find(|spec| has(spec, "phase", "done"))
            .unwrap_or_default();
        Ok(!answer.is_empty())
    })?;
    for (name, start) in [
        ("address", ""),
        ("requester", ""),
        ("source", "lookup/lookup.Name.v1/"),
    ] {
        let line = format!("{name}: {start}");
        if !store::Read::of(answer.as_bytes())
            .all(name)
            .any(|value| value.starts_with(start))
        {
            return Err(format!("lookup's answer has no {line} line:\n{answer}"));
        }
    }
    tool.expect(&["intents", "install"], true, "")?;
    tool.expect(&["apply", "shutdown"], true, "")
}

/// Copies the folder `from` to `to`, files and folders.
pub(super) fn copy_tree(from: &Path, to: &Path) -> Result {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}
