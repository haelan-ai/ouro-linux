// SPDX-License-Identifier: MPL-2.0

//! Check that observed records agree with the programs and definitions the
//! machine reports.

use super::history::mirror_token;
use super::models::model_over_apid;
use crate::interactive::tell_monitor;
use crate::scenarios::{count_over_apid, over_apid};
use lab::{has, value};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

/// Follow the records the booted system actually published. The reader
/// reaches the node through the same relay as a remote client.
pub(super) fn check_navigation(client: &mut store::client::Client) -> Result<(), String> {
    use std::num::NonZeroU32;
    use store::client::navigation::{Point, Role};
    use store::{Collection, Key};

    let mut reader = client.reader();
    let limit = NonZeroU32::new(8).unwrap();
    let read = |err: store::client::Error| format!("reading the node's relationships: {err}");
    let system = Key::of("node.System.v1.state", "init");
    let program = Key::of("node.Program.v1.state", "init");
    if reader
        .describe(&system.collection())
        .map_err(read)?
        .is_none()
        || reader.get(&program).map_err(read)?.is_none()
    {
        return Err("init or its system schema is missing".into());
    }
    let members = reader.members(&system).page(limit).map_err(read)?;
    let member = members
        .iter()
        .find(|edge| edge.target == Point::from(&program))
        .ok_or("init is missing from its system")?;
    if !reader
        .links(&system)
        .page(limit)
        .map_err(read)?
        .contains(member)
    {
        return Err("the system does not link its own member".into());
    }
    let mut incoming = reader.references(&program);
    while !incoming.page(limit).map_err(read)?.contains(member) {
        if incoming.finished() {
            return Err("the program does not lead back to its system".into());
        }
    }

    // DNS can be working or failing. In either case its judgment
    // identifies the collection from which it drew the evidence.
    let resolvable = Point::Condition {
        namespace: "network".into(),
        name: "resolvable".into(),
    };
    let lookups = Point::Collection(Collection::of("network.Lookup.v1.telemetry"));
    if !reader
        .why(resolvable)
        .page(limit)
        .map_err(read)?
        .iter()
        .any(|edge| edge.target == lookups)
    {
        return Err("the resolver did not cite its lookup collection".into());
    }

    // The clock setting has no name. Give its publisher a chance to
    // report the signed apply before looking for its change record.
    let setting = Key::only("time.Sync.v1.configuration");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let changes = reader.history(&setting).page(limit).map_err(read)?;
        let published = changes.iter().any(|edge| {
            let Point::Record(key) = &edge.source else {
                return false;
            };
            edge.role == Role::Change && key.r#type == "history.Change.v1.state"
        });
        if published {
            break;
        }
        if Instant::now() >= deadline {
            return Err("no published change for the clock setting".into());
        }
        thread::sleep(Duration::from_millis(200));
    }
    println!(
        "xtask: followed init membership both ways, DNS evidence and the clock setting's history"
    );
    Ok(())
}

pub(super) fn check_definitions(
    client: &mut store::client::Client,
) -> std::result::Result<(), String> {
    use config::foundation::{Behavior, distribution, standard};
    use store::{Read, names};
    let definitions = distribution();
    for definition in &definitions {
        let k = definition.key;
        let key = store::Key::new(k.namespace, &k.collection(), &k.id());
        let record = client
            .get(&key)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("missing definition {key}"))?;
        let fields = Read::of(&record.spec);
        let contract = definition.category.contract();
        if fields.get("description") != Some(definition.description)
            || fields.get("category") != Some(definition.category.name())
            || fields.get("behavior") != (!contract.is_empty()).then_some(contract)
            || fields
                .all("uses")
                .ne(definition.dependencies().iter().map(|k| k.address()))
        {
            return Err(format!(
                "the published definition at {key} differs from this release"
            ));
        }
    }
    // Audit what the release actually claimed. Authorization continues
    // to use the writer, class and grants independently of this check.
    let mut checked = 0;
    for (collection, _, _) in client.types(None).map_err(|e| e.to_string())? {
        let Some(ty) = collection.r#type.strip_suffix(".schema") else {
            continue;
        };
        if !names::is_type(ty) {
            continue;
        }
        let expected = names::facet(ty)
            .and_then(standard::behavior)
            .ok_or_else(|| format!("no standard facet declared for {ty}"))?;
        let key = store::Key::new(collection.namespace(), &collection.r#type, "default");
        let schema = client
            .get(&key)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("missing published schema {key}"))?;
        let fields = Read::of(&schema.spec);
        let actual = match (fields.get("class"), fields.get("lifetime")) {
            (Some("state"), None) => Behavior::Observation,
            (Some("secret"), None) => Behavior::Secret,
            (Some("intent"), None) => Behavior::Configuration,
            (Some("intent"), Some(_)) => {
                let request = store::Collection::new(collection.namespace(), ty);
                let binding = store::request::Binding::read(&request, &schema.spec)
                    .ok_or_else(|| format!("{ty} has no declared result"))?;
                if names::facet(&binding.result.r#type) != Some(standard::RESULT.key.name) {
                    return Err(format!(
                        "{ty} names an unexpected result {}",
                        binding.result
                    ));
                }
                Behavior::Request
            }
            _ => return Err(format!("{ty} has no recognized contract")),
        };
        if expected != actual {
            return Err(format!(
                "{ty} describes {} but claims {}",
                expected.name(),
                actual.name()
            ));
        }
        checked += 1;
    }
    if checked == 0 {
        return Err("no visible schemas to compare with the standard library".into());
    }
    println!(
        "xtask: matched {} definitions and {checked} live contracts",
        definitions.len()
    );
    Ok(())
}

/// Reads the test disk's record from the host through apid, the way a
/// client off the node would, and returns its size line.
/// The fixture's secret, a sensitive field: every read over the API shows
/// it masked, and its plain text is nowhere a client can read, the
/// history included.
fn masked_over_apid(client: &mut store::client::Client) -> std::result::Result<(), String> {
    let plain = mirror_token();
    let key = store::Key::only("fixture.Secret.v1.state");
    let deadline = Instant::now() + Duration::from_secs(30);
    let spec = loop {
        let spec = client
            .get(&key)
            .map_err(|err| format!("reading {key}: {err}"))?
            .map(|r| String::from_utf8_lossy(&r.spec).into_owned());
        match spec {
            Some(spec) => break spec,
            None if Instant::now() > deadline => return Err(format!("{key} never appeared")),
            None => thread::sleep(Duration::from_millis(500)),
        }
    };
    if !has(
        &spec,
        "token",
        "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}",
    ) || spec.contains(plain)
    {
        return Err(format!("{key}'s token wasn't masked: {spec:?}"));
    }
    let schema = client
        .get(&store::Key::only("fixture.Secret.v1.state.schema"))
        .map_err(|err| err.to_string())?
        .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
        .unwrap_or_default();
    if !schema.contains("sensitive") {
        return Err(format!(
            "fixture.Secret.v1.state's schema doesn't mark token sensitive: {schema:?}"
        ));
    }
    Ok(())
}

/// The kernel's own line from the disk growing, fit to the run's driver
/// set, is one `kernel.Fault.v1.telemetry` record from the kernel; growing it
/// again (to the size it has, which the kernel says again) raises its count
/// and makes no second record. The history's part is the next boot's to
/// read (`boot_before_faults`): this boot ends with the client.
pub(super) fn faults_over_apid(port: u16, disk: &Path) -> std::result::Result<String, String> {
    let mut client =
        over_apid(port, Some(Duration::from_secs(10))).map_err(|err| err.to_string())?;
    let faults = store::Collection::of("kernel.Fault.v1.telemetry");
    let read = |client: &mut store::client::Client| {
        client
            .list(&faults)
            .map_err(|err| format!("listing {faults}: {err}"))
    };
    let counted = |client: &mut store::client::Client,
                   count: &str|
     -> std::result::Result<Option<store::Record>, String> {
        let records = read(client)?;
        let fault = records.iter().find(|record| {
            let spec = store::Read::of(&record.spec);
            spec.get("driver") == Some("virtio_blk")
                && spec.get("code") == Some("vda")
                && spec.get("count") == Some(count)
                && spec.source() == Some("kernel")
        });
        if records.len() > 1 {
            return Err(format!("more than one fault record: {records:?}"));
        }
        Ok(fault.cloned())
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let first = loop {
        if let Some(fault) = counted(&mut client, "1")? {
            break fault;
        }
        if Instant::now() > deadline {
            return Err(format!(
                "no fault record of the disk growing: {:?}",
                read(&mut client)?
            ));
        }
        thread::sleep(Duration::from_millis(500));
    };
    let id = first.key.id.clone();
    tell_monitor(disk, &["block_resize disk 1G"]).map_err(|err| err.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if counted(&mut client, "2")?.is_some() {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!(
                "growing the disk again didn't count it again: {:?}",
                read(&mut client)?
            ));
        }
        thread::sleep(Duration::from_millis(500));
    }
    Ok(format!(
        "the kernel's own line from the disk growing made kernel.Fault.v1.telemetry/{id}; again, it counted 2 in the same record"
    ))
}

fn modules_over_apid(client: &mut store::client::Client) -> std::result::Result<String, String> {
    let key = store::Key::of("kernel.Module.v1.state", "broken");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let spec = client
            .get(&key)
            .map_err(|err| format!("reading {key}: {err}"))?
            .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
            .unwrap_or_default();
        if has(&spec, "state", "failed")
            && value(&spec, "reason").is_some()
            && has(&spec, "file", "/lib/modules/broken.ko")
        {
            return Ok(
                "a module that isn't one was published failed, and the node booted on".into(),
            );
        }
        if Instant::now() > deadline {
            return Err(format!(
                "{key} isn't a failed module with a reason and its file: {spec:?}"
            ));
        }
        thread::sleep(Duration::from_millis(500));
    }
}

/// Every namespace describes what it writes and has what its programs
/// wait on: no `<namespace>/described` or `<namespace>/satisfied` is
/// unmet, within `wait`. Says which are, and why, if any stays so.
pub(super) fn described_and_satisfied(
    client: &mut store::client::Client,
    wait: Duration,
) -> std::result::Result<(), String> {
    let deadline = Instant::now() + wait;
    loop {
        let unmet: Vec<String> = client
            .conditions(None)
            .map_err(|err| format!("reading the conditions through api: {err}"))?
            .into_iter()
            .filter(|c| !c.status && (c.name == store::DESCRIBED || c.name == store::SATISFIED))
            .map(|c| format!("{}/{}: {}", c.namespace, c.name, c.reason))
            .collect();
        if unmet.is_empty() {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!("unmet: {}", unmet.join("; ")));
        }
        thread::sleep(Duration::from_millis(500));
    }
}

pub(super) fn read_disk_over_apid(port: u16) -> std::result::Result<String, String> {
    let disk = store::Key::of("storage.Disk.v1.state", "vda");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        // QEMU accepts on the host before the machine has answered, so a
        // connection made before eth0 has its address just hangs: give up
        // on it soon and try again.
        let read = over_apid(port, Some(Duration::from_millis(250)))
            .map_err(|err| err.to_string())
            .and_then(|mut client| client.get(&disk).map_err(|err| err.to_string()));
        match read {
            Ok(Some(vda)) => {
                let spec = String::from_utf8_lossy(&vda.spec).into_owned();
                let size = value(&spec, "size")
                    .map(|size| format!("size={size}"))
                    .ok_or_else(|| format!("{disk} has no size"))?;
                let count = count_over_apid(port)?;
                // The model check runs here, while the client checks the
                // node, so the host's turn below stays short.
                let mut client = over_apid(port, Some(Duration::from_secs(10)))
                    .map_err(|err| err.to_string())?;
                let connect = || {
                    over_apid(port, Some(Duration::from_secs(10))).map_err(|err| err.to_string())
                };
                model_over_apid(&mut client, &connect)?;
                // The model's file, as the partition holds it, names the
                // document that loads it.
                let files = client
                    .list(&store::Collection::of("inference.File.v1.state"))
                    .map_err(|err| format!("listing the model files: {err}"))?;
                if !files.iter().any(|file| {
                    store::Read::of(&file.spec)
                        .all("named")
                        .any(|named| named.contains("stories"))
                }) {
                    return Err(format!(
                        "no model file names the stories document: {files:?}"
                    ));
                }
                let module = modules_over_apid(&mut client)?;
                masked_over_apid(&mut client)?;
                // After boot, every namespace is described and satisfied.
                described_and_satisfied(&mut client, Duration::from_secs(30))
                    .map_err(|why| format!("after boot: {why}"))?;
                // Boot is driven by events: storage says when the disks
                // are scanned and the volumes opened, which config, api
                // and init's lock wait on, polling nothing.
                let storage = client
                    .conditions(Some("storage"))
                    .map_err(|err| format!("reading storage's conditions: {err}"))?;
                let met = <platform::Storage as platform::Want>::MET;
                let names = met.iter().map(|(_, name)| *name);
                for name in std::iter::once("scanned").chain(names) {
                    if !storage.iter().any(|c| c.name == name && c.status) {
                        return Err(format!("storage/{name} doesn't hold: {storage:?}"));
                    }
                }
                // What config keeps fits its slot, and says so: config/saved
                // holds, and the saved state gives both sizes.
                let config = client
                    .conditions(Some("config"))
                    .map_err(|err| format!("reading config's conditions: {err}"))?;
                if !config.iter().any(|c| c.name == "saved" && c.status) {
                    return Err(format!("config/saved doesn't hold: {config:?}"));
                }
                let saved = client
                    .get(&store::Key::only("config.Saved.v1.state"))
                    .map_err(|err| err.to_string())?
                    .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
                    .unwrap_or_default();
                let bytes = |field: &str| value(&saved, field).and_then(|n| n.parse::<u64>().ok());
                match (bytes("kept-bytes"), bytes("slot-bytes")) {
                    (Some(kept), Some(slot)) if kept <= slot => {}
                    _ => {
                        return Err(format!(
                            "config's saved state doesn't show what it keeps fitting its slot: {saved:?}"
                        ));
                    }
                }
                return Ok(format!(
                    "{size}; watched the whole store: {count} records; the test model was loaded from the models partition and streamed the story the host's run of it tells; {module}"
                ));
            }
            Ok(None) | Err(_) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => return Err(format!("{disk} never appeared")),
            Err(err) => return Err(err),
        }
    }
}

/// Checks apid's boundary from the host: a direct write is refused, and the
/// network's config, read back through apid, applies again unchanged.
/// How many schemas, namespaces and conditions of `records`, a whole
/// store's snapshot, and `conditions`, every one set, say what they are;
/// or the first that doesn't: a state, secret or intent schema (config's
/// own, which its owner publishes, aside), or a field of one, with no
/// Every schema the node serves, and every namespace and condition, says
/// what it is and uses only the closed vocabulary `store::described::WORDS`
/// admits. Fails when it finds none of a kind, so it never passes on
/// nothing.
pub(crate) fn undescribed(
    records: &[store::Record],
    conditions: &[store::Condition],
) -> std::result::Result<(usize, usize, usize), String> {
    let (mut schemas, mut namespaces) = (0, 0);
    let mut declared: std::collections::BTreeMap<&str, Vec<String>> = Default::default();
    let mut described_types: std::collections::BTreeSet<(&str, &str)> = Default::default();
    for record in records {
        let Some(r#type) = record.key.r#type.strip_suffix(".schema") else {
            continue;
        };
        if record.key.id != "default" {
            continue;
        }
        let published = String::from_utf8_lossy(&record.spec);
        let class = published.lines().next().unwrap_or_default();
        let namespace = r#type == record.key.namespace();
        match class {
            "class: state" | "class: secret" | "class: intent" if !namespace => {
                schemas += 1;
                described_types.insert((record.key.namespace(), r#type));
            }
            "class: namespace" if namespace => namespaces += 1,
            _ => return Err(format!("{} has unexpected class {class:?}", record.key)),
        }
        store::described::published(&published)
            .map_err(|why| format!("{} says nothing of itself: {why}", record.key))?;
        if namespace {
            declared.insert(
                record.key.namespace(),
                published
                    .lines()
                    .filter_map(|l| l.strip_prefix("  - name: "))
                    .map(str::to_owned)
                    .collect(),
            );
        }
    }
    if schemas == 0 || namespaces == 0 || conditions.is_empty() {
        return Err(format!(
            "read {schemas} schemas, {namespaces} namespaces and {} conditions: none of a kind is nothing checked",
            conditions.len()
        ));
    }
    // Every namespace that holds a record says what it is, every program
    // says what it is in its declaration's words, and every record's type
    // has a schema describing it.
    for record in records {
        let namespace = record.key.namespace();
        if !declared.contains_key(namespace) {
            return Err(format!(
                "{namespace}, which holds {}, says nothing of itself",
                record.key
            ));
        }
        if record.key.r#type == "node.Program.v1.state" {
            let spec = String::from_utf8_lossy(&record.spec);
            if record.key.id != "init"
                && value(&spec, "description").is_none_or(|d| d.trim().is_empty())
            {
                return Err(format!(
                    "{} says nothing of what the program is",
                    record.key
                ));
            }
        }
        if !record.key.r#type.ends_with(".schema")
            && !described_types.contains(&(namespace, record.key.r#type.as_str()))
        {
            return Err(format!("{} has no schema describing its type", record.key));
        }
    }
    let mut waiting = std::collections::BTreeSet::new();
    for condition in conditions {
        // The store's own, in a namespace nothing has described: its
        // program hasn't run, and nothing undescribed is in it.
        if !declared.contains_key(condition.namespace.as_str()) {
            let namespace = &condition.namespace;
            match (condition.name.as_str(), condition.status) {
                // Its program waits on a want nobody produces, and hasn't
                // run: nothing undescribed is in it.
                (store::SATISFIED, false) => {
                    waiting.insert(format!("{namespace} ({})", condition.reason));
                    continue;
                }
                (store::SATISFIED, true) => {
                    return Err(format!(
                        "{namespace} is satisfied and says nothing of itself: its program runs and has claimed nothing"
                    ));
                }
                (store::DESCRIBED, _) => {
                    return Err(format!(
                        "{namespace}/described is set and {namespace} says nothing of itself: a claim was refused, so its program ran and doesn't describe itself: {}",
                        condition.reason
                    ));
                }
                _ => {}
            }
        }
        let described = declared
            .get(condition.namespace.as_str())
            .is_some_and(|names| names.contains(&condition.name));
        if !described {
            return Err(format!(
                "{}/{}: no schema of {} describes it",
                condition.namespace, condition.name, condition.namespace
            ));
        }
    }
    for namespace in &waiting {
        println!("xtask: {namespace} is not yet described: its program has not run");
    }
    Ok((schemas, namespaces, conditions.len()))
}

/// The `.series.schema` keys for every state type published in
/// `records`, in record order: series schemas are built on read and appear
/// in no snapshot, so the sweep fetches each one explicitly.
pub(crate) fn series_schema_keys(records: &[store::Record]) -> Vec<store::Key> {
    records
        .iter()
        .filter_map(|record| {
            if record.key.id != "default" {
                return None;
            }
            let r#type = record.key.r#type.strip_suffix(".schema")?;
            if r#type == record.key.namespace() || r#type.ends_with(store::series::SUFFIX) {
                return None;
            }
            let published = String::from_utf8_lossy(&record.spec);
            (published.lines().next() == Some("class: state")).then(|| {
                store::Key::new(
                    record.key.namespace(),
                    &format!("{type}{}.schema", store::series::SUFFIX),
                    "default",
                )
            })
        })
        .collect()
}
