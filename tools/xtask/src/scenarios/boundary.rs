// SPDX-License-Identifier: MPL-2.0

//! Exercise what an authenticated caller may observe or change through the
//! API.

use super::installation::stamped_manifest;
use super::models::fuzz;
use super::records::{described_and_satisfied, series_schema_keys, undescribed};
use super::releases::program_limits;
use crate::image::Image;
use crate::scenarios::{handshake, over_apid};
use crate::{ceremony, credentials, secureboot};
use lab::value;
use std::time::{Duration, Instant};
use std::{fs, thread};

pub(super) fn boundary_over_apid(port: u16) -> std::result::Result<String, String> {
    // Without TLS and the admin's certificate, nothing gets through.
    let plain = store::client::Client::connect_tcp(
        &format!("127.0.0.1:{port}"),
        Some(Duration::from_secs(10)),
    )
    .and_then(|mut client| {
        client
            .list(&store::Collection::new("boot", "boot.Slot.v1.state"))
            .map_err(std::io::Error::other)
    });
    if let Ok(slots) = plain {
        return Err(format!("a client without TLS read {} slots", slots.len()));
    }

    // A certificate the organization signed, but not with its access CA,
    // gets nothing either, whatever permissions it names: a node CA's
    // client is another node, which may only ask this one to attest.
    let stranger = credentials::client("stranger", &credentials::ADMIN, "node-ca")
        .map_err(|err| err.to_string())?;
    let refused = store::client::Client::connect_tls(
        &format!("127.0.0.1:{port}"),
        &stranger,
        Some(Duration::from_secs(10)),
    )
    .and_then(|mut client| {
        client
            .list(&store::Collection::new("boot", "boot.Slot.v1.state"))
            .map_err(std::io::Error::other)
    });
    // Refused, or, as the types it may not read are to it, nothing there.
    if let Ok(slots) = &refused
        && !slots.is_empty()
    {
        return Err(format!(
            "a client the access CA didn't sign read {} slots",
            slots.len()
        ));
    }

    // Every claimed type's class is published beside its schema, and the
    // node refuses to have its state applied.
    let mut admin =
        over_apid(port, Some(Duration::from_secs(10))).map_err(|err| err.to_string())?;
    for (namespace, r#type, class) in [
        (
            "network",
            "network.Link.v1.state",
            "class: state\ntype: map\nfields:\n  - name: carrier\n    type: integer",
        ),
        (
            "node",
            "node.Reboot.v1.action",
            "class: intent\nlifetime: 3600\ndescription: restarts",
        ),
        (
            "network",
            "network.Offer.v1.check",
            "class: intent\nlifetime: 300\ndescription: asks",
        ),
        (
            "network",
            "network.Reset.v1.action",
            "class: intent\nlifetime: 3600\ndescription: ",
        ),
        ("trust", "trust.Recovery.v1.secret", "class: secret\n"),
        (
            "network",
            "network.Link.v1.configuration",
            "class: intent\n",
        ),
    ] {
        let schema = store::Key::new(namespace, &format!("{type}.schema"), "default");
        let published = admin
            .get(&schema)
            .map_err(|err| format!("reading {schema}: {err}"))?
            .map(|schema| String::from_utf8_lossy(&schema.spec).into_owned());
        // The class first, then each wanted line somewhere after it, as
        // the start of a line: what else a schema says (such as the tab a
        // console shows it on) comes and goes without this check.
        let holds = published.as_deref().is_some_and(|spec| {
            let mut wanted = class.lines().filter(|line| !line.is_empty());
            spec.lines().next() == wanted.next()
                && wanted.all(|line| spec.lines().any(|have| have.starts_with(line)))
        });
        if !holds {
            return Err(format!("{type}'s class was published as {published:?}"));
        }
    }
    // Check the declared inputs for every facet. Also retain the entire
    // original inventory check on this release, including its minimum,
    // so a missing declaration cannot silently shrink the test.
    let mut watch = over_apid(port, Some(Duration::from_secs(10)))
        .map_err(|err| err.to_string())?
        .watch_all()
        .map_err(|err| err.to_string())?;
    let records = match watch.next_event().map_err(|err| err.to_string())? {
        store::Event::Snapshot(records) => records,
        other => return Err(format!("the whole-store watch began with {other:?}")),
    };
    let mut described = 0;
    for record in &records {
        let key = &record.key;
        let original = key.r#type.ends_with(".state.schema");
        let declaration =
            store::telemetry::discover(&key.namespace, &key.r#type, &key.id, &record.spec);
        if !original && !declaration.as_ref().is_some_and(|d| d.input) {
            continue;
        }
        let published = String::from_utf8_lossy(&record.spec);
        if !published.starts_with("class: state\n") {
            return Err(format!("{} isn't a state's: {published:?}", record.key));
        }
        // Its fields, at the top level: each `  - name:` to the next.
        let mut fields: Vec<(String, String)> = Vec::new();
        for line in published.lines() {
            if let Some(name) = line.strip_prefix("  - name: ") {
                fields.push((name.to_owned(), String::new()));
            } else if let Some((_, body)) = fields.last_mut() {
                body.push_str(line);
                body.push('\n');
            }
        }
        if fields.is_empty() {
            continue;
        }
        described += usize::from(original);
        for (name, body) in fields {
            if !body.contains("value: fact") && !body.contains("value: measurement") {
                return Err(format!(
                    "{}'s field {name} is neither a fact nor a measurement",
                    record.key
                ));
            }
        }
    }
    // Those it describes today: boot's, storage's, the network's,
    // time's, the kernel's and more; fewer would mean a plugin stopped.
    if described < 8 {
        return Err(format!(
            "only {described} state types describe their fields"
        ));
    }
    // Everything a reader can be handed says what it is: every state,
    // secret and intent schema and each of its fields, every namespace,
    // every condition set; the first that doesn't fails it, by name.
    let conditions = admin
        .conditions(None)
        .map_err(|err| format!("reading the conditions: {err}"))?;
    let (schemas, namespaces, said) = undescribed(&records, &conditions)?;
    let mut series_schemas = 0;
    for key in series_schema_keys(&records) {
        if let Some(schema) = admin
            .get(&key)
            .map_err(|err| format!("reading {key}: {err}"))?
        {
            let published = String::from_utf8_lossy(&schema.spec);
            store::described::published(&published)
                .map_err(|why| format!("{key} says nothing of itself: {why}"))?;
            series_schemas += 1;
        }
    }
    if series_schemas == 0 {
        return Err("read 0 series schemas: none is nothing checked".to_owned());
    }
    // Every claimed type on the node (including config kinds with no
    // documents yet) publishes its schema, and the node publishes config
    // kinds among them.
    let claimed = admin
        .types(None)
        .map_err(|err| format!("reading the claimed types: {err}"))?;
    for (collection, _, _) in &claimed {
        if collection.r#type.ends_with(".schema") {
            continue;
        }
        let schema = store::Key::new(
            &collection.namespace,
            &format!("{}.schema", collection.r#type),
            "default",
        );
        if !records.iter().any(|record| record.key == schema) {
            return Err(format!(
                "{collection} is claimed with no schema at {schema}"
            ));
        }
    }
    let config_kinds = records
        .iter()
        .filter(|record| {
            record.key.id == "default"
                && record.key.r#type.ends_with(".schema")
                && String::from_utf8_lossy(&record.spec).starts_with("class: intent\n")
                && !String::from_utf8_lossy(&record.spec)
                    .lines()
                    .any(|line| line.starts_with("lifetime: "))
        })
        .count();
    if config_kinds == 0 {
        return Err("the node publishes no config kind schemas".to_owned());
    }
    println!(
        "xtask: every schema ({schemas}, {config_kinds} config kinds), series schema ({series_schemas}), namespace ({namespaces}) and condition ({said}) the node publishes says what it is"
    );
    // Sensitive values are the node's own: over the API, reading one,
    // or listing them, is refused, admin or not.
    let sensitive = store::Key::new("trust", "trust.Recovery.v1.state", "default");
    if let Ok(read) = admin.get_sensitive(&sensitive) {
        return Err(format!(
            "a sensitive read over the API was allowed: {read:?}"
        ));
    }
    if let Ok(listed) =
        admin.list_sensitive(&store::Collection::new("trust", "trust.Recovery.v1.state"))
    {
        return Err(format!(
            "a sensitive listing over the API was allowed: {listed:?}"
        ));
    }
    // What the image pins, as trust publishes it: each anchor's SHA-256,
    // and each one the ceremony's own fingerprints name.
    let anchors = admin
        .get(&store::Key::new(
            "trust",
            "trust.Anchors.v1.state",
            "default",
        ))
        .map_err(|err| format!("reading the anchors: {err}"))?
        .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
        .unwrap_or_default();
    // The ceremony writes them `AB:CD:…`; trust, plain lowercase hex.
    let fingerprints = fs::read_to_string(ceremony::dir().join("public/fingerprints"))
        .ok()
        .map(|text| text.replace(':', "").to_lowercase());
    for name in ["release", "access", "config", "node"] {
        let held = value(&anchors, name);
        let Some(pinned) = held
            .as_deref()
            .and_then(|held| held.strip_prefix("sha256:"))
        else {
            return Err(format!("the anchors don't name {name}: {anchors:?}"));
        };
        if fingerprints
            .as_ref()
            .is_some_and(|known| !known.contains(pinned))
        {
            return Err(format!(
                "the image pins a {name} the ceremony doesn't know: {pinned}"
            ));
        }
    }
    program_limits(&mut admin)?;
    // Grants are left out of a known-good mark: claimed unmarked.
    let grants = store::Key::new("api", "api.Grant.v1.state.schema", "default");
    let published = admin
        .get(&grants)
        .map_err(|err| format!("reading {grants}: {err}"))?
        .map(|schema| String::from_utf8_lossy(&schema.spec).into_owned())
        .unwrap_or_default();
    if !published.lines().any(|line| line == "mark: no") {
        return Err(format!(
            "api.Grant.v1.state wasn't claimed unmarked: {published:?}"
        ));
    }
    // The client's notes are its state: written by it, never applied.
    let state = "api:\n  namespace: fixture\n  kind: Note\n  version: v1\nspec:\n  name: first\n";
    match admin.apply(state) {
        Ok((false, verdicts))
            if verdicts.iter().any(|v| {
                v.rejection
                    .as_deref()
                    .is_some_and(|why| why.contains("is state: the node's to write"))
            }) => {}
        other => return Err(format!("applying a state type got {other:?}")),
    }

    // A client the access CA let in may make only the calls its
    // certificate permits: one with `read` reads, and is refused an apply
    // and a reboot, by name.
    let reader =
        credentials::client("reader", &["r"], "access-ca").map_err(|err| err.to_string())?;
    let mut reader = store::client::Client::connect_tls(
        &format!("127.0.0.1:{port}"),
        &reader,
        Some(Duration::from_secs(10)),
    )
    .map_err(|err| format!("connecting as a reader: {err}"))?;
    reader
        .list(&store::Collection::new("boot", "boot.Slot.v1.state"))
        .map_err(|err| format!("a reader couldn't read: {err}"))?;
    for (what, refused) in [
        (
            "an apply",
            // The intake refuses it, as a verdict.
            match reader.apply("") {
                Ok((false, verdicts)) => verdicts.into_iter().find_map(|v| v.rejection),
                _ => None,
            },
        ),
        ("a reboot", reader.reboot().err().map(|err| err.to_string())),
    ] {
        // Refused by name, or, for an intent no letter it holds reaches,
        // as a kind that isn't there.
        match refused {
            Some(why) if why.contains("needs ") || why.contains("has no kind") => {}
            other => return Err(format!("a reader's {what} got {other:?}")),
        }
    }
    // Rebooting is an intent, which needs x:node.Reboot: to one who may
    // only read and apply config, it isn't there.
    let applier =
        credentials::client("applier", &["rw"], "access-ca").map_err(|err| err.to_string())?;
    let mut applier = store::client::Client::connect_tls(
        &format!("127.0.0.1:{port}"),
        &applier,
        Some(Duration::from_secs(10)),
    )
    .map_err(|err| format!("connecting as an applier: {err}"))?;
    match applier.reboot() {
        Err(err)
            if err
                .to_string()
                .contains("node has no kind Reboot version v1") => {}
        other => return Err(format!("an applier's reboot got {other:?}")),
    }
    // The node takes only signed config: the applier's own, unsigned, is
    // refused, and changes nothing.
    let unsigned = applier
        .config(Some("network"))
        .map_err(|err| format!("reading the config as an applier: {err}"))?;
    match applier.apply(&unsigned) {
        Ok((false, verdicts))
            if verdicts.iter().any(|v| {
                v.rejection
                    .as_deref()
                    .is_some_and(|why| why.starts_with("this node takes only signed config"))
            }) => {}
        other => return Err(format!("an unsigned apply got {other:?}")),
    }
    // The recovery phrase is a secret that needs `r:trust.Recovery`: state
    // gives a reader nothing, whatever the reader says it holds, as if no
    // phrase waited.
    reader.set_permissions(&["r:trust.Recovery"]);
    match reader.fetch(&store::Key::new(
        "trust",
        "trust.Recovery.v1.secret",
        "default",
    )) {
        Ok(None) => {}
        other => {
            return Err(format!(
                "a reader's fetch of the recovery phrase got {other:?}"
            ));
        }
    }
    // Nor may it hold a seat at a model: that needs x on
    // inference.Generation, as any call that runs a model does.
    match reader.seat("stories", |_| {}).map(drop) {
        Err(err)
            if err
                .to_string()
                .contains("this call needs x:inference.Generation") => {}
        other => return Err(format!("a reader's seat got {other:?}")),
    }

    // The handshake: TLS 1.3 with the hybrid post-quantum key exchange,
    // and nothing older or weaker, as openssl, a client of its own, sees.
    let negotiated = handshake(port, &["-tls1_3", "-groups", "X25519MLKEM768"])?;
    if !negotiated.contains("X25519MLKEM768") {
        return Err(format!(
            "the handshake with apid wasn't post-quantum: {negotiated}"
        ));
    }
    for weaker in [&["-tls1_3", "-groups", "X25519"][..], &["-tls1_2"][..]] {
        if handshake(port, weaker).is_ok_and(|out| out.contains("Protocol version")) {
            return Err(format!("apid took a handshake with {}", weaker.join(" ")));
        }
    }

    let mut client =
        over_apid(port, Some(Duration::from_secs(10))).map_err(|err| err.to_string())?;
    let link = store::Key::new("network", "network.Link.v1.configuration", "eth0");
    match client.create(link, store::Written::sent(b"up=0".to_vec())) {
        Err(store::client::Error::Store(store::Error::Denied(_))) => {}
        other => return Err(format!("a direct write through apid got {other:?}")),
    }

    // What the machine attests, checked here: its TPM's quote for a fresh
    // nonce, the logs replayed to it, the UKI in it the very one this run
    // built and signed, and the plugins it has run in IMA's list.
    let mut nonce = [0u8; 32];
    fs::File::open("/dev/urandom")
        .and_then(|mut random| std::io::Read::read_exact(&mut random, &mut nonce))
        .map_err(|err| err.to_string())?;
    let evidence = client
        .attest(&nonce)
        .map(attest::Evidence::from)
        .map_err(|err| format!("attesting through api: {err}"))?;
    let verified = attest::verify(&evidence, &nonce, &client.exporter())
        .map_err(|err| format!("the attestation: {err}"))?;
    // The run's stamped release: its signed image, its manifest and its
    // stamp.
    let release = host::stamp::read_release(&Image::Run.release(true))?;
    let expected = secureboot::authenticode(&release.boot).map_err(|err| err.to_string())?;
    let image: String = verified
        .image
        .unwrap_or_default()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if image != expected {
        return Err(format!(
            "the attested UKI is {image}, not the one built, {expected}"
        ));
    }
    // As a verifier finds its release: the stamp, signed with db,
    // names the attested hash and a release hash; the release manifest,
    // signed with the release key, names that.
    let certificate =
        |name: &str| fs::read_to_string(ceremony::certificate(name)).map_err(|err| err.to_string());
    if release.stamp.is_none() {
        return Err("the run's release isn't stamped".into());
    }
    let manifest = stamped_manifest(
        &release,
        &certificate("release")?,
        &certificate("db")?,
        verified.image,
    )?;
    // Once the disks were open, init locked their keys, before it
    // started apid, which served this.
    if !verified.locked {
        return Err("the attestation says the disk keys weren't locked".into());
    }
    let ran = |path: &str| verified.programs.iter().any(|(file, _)| file == path);
    if !ran("/bin/plugins/network") || !ran("/bin/plugins/api") {
        return Err(format!(
            "IMA's list lacks the plugins: {:?}",
            verified.programs
        ));
    }
    // And every program it ran is one its signed release names, by digest:
    // the image's and the extensions' alike.
    // IMA measures before it refuses, so the client's copy of itself in
    // memory, which IMA refused to run, is in the list too: that one alone
    // is expected.
    let unexpected: Vec<_> = attest::unexpected(&verified.programs, &manifest)
        .into_iter()
        .filter(|(path, _)| !path.starts_with("/memfd:client"))
        .collect();
    if !unexpected.is_empty() {
        return Err(format!(
            "the node ran programs its release doesn't name: {unexpected:?}"
        ));
    }

    // The programs' logs, which init keeps: init's own, and every
    // program's merged.
    let logs = client
        .logs(Some("init"), 0)
        .map_err(|err| format!("reading init's log through api: {err}"))?;
    if !logs
        .iter()
        .any(|record| record.text.starts_with("init: started /bin/state"))
    {
        return Err(format!(
            "init's log through apid lacks its start of state: {logs:?}"
        ));
    }
    // The kernel's messages, init's journal `dmesg`: the boot's own,
    // such as ACPI's, which the console showed too.
    let kernel = client
        .logs(Some("dmesg"), 0)
        .map_err(|err| format!("reading the kernel's journal through api: {err}"))?;
    if !kernel.iter().any(|record| record.text.contains("ACPI:")) {
        return Err(format!(
            "the kernel's journal through apid lacks ACPI's lines: {} records",
            kernel.len()
        ));
    }
    let all = client
        .logs(None, 20)
        .map_err(|err| format!("reading the logs through api: {err}"))?;
    if all.len() != 20 || !all.windows(2).all(|pair| pair[0].time <= pair[1].time) {
        return Err(format!(
            "the last 20 log lines through apid came back as {all:?}"
        ));
    }

    let settings = client
        .config(Some("network"))
        .map_err(|err| format!("reading the config through api: {err}"))?;
    fuzz(&mut client, &settings)?;
    // An edit of config that changed since it was read is refused.
    let stale = settings.replacen("up: true", "up: false", 1);
    match client.apply_with_parent(&stale, Some("network"), "an older config") {
        Ok((false, verdicts))
            if verdicts.iter().any(|v| {
                v.rejection.as_deref().is_some_and(|why| {
                    why.starts_with("this apply was made against an older config")
                })
            }) => {}
        other => {
            return Err(format!(
                "an edit of a stale read through apid got {other:?}"
            ));
        }
    }
    match client.apply_with_parent(&settings, Some("network"), &settings) {
        Ok((true, _)) => {}
        other => return Err(format!("applying config through apid got {other:?}")),
    }
    // At the end, as after boot: every namespace described and satisfied.
    described_and_satisfied(&mut client, Duration::from_secs(10))
        .map_err(|why| format!("at the end: {why}"))?;
    Ok("every namespace was described and satisfied, the TPM's quote verified, with the UKI this run signed and the plugins in IMA's list, every program it ran named by its release, the handshake was TLS 1.3 with X25519MLKEM768 and nothing weaker was taken, a client without TLS was refused, a direct write was refused, the programs' logs and the kernel's were read, 200 fuzzed applies were each refused and the node kept answering, an edit of a stale read was refused, and config read back and applied based on that read".to_owned())
}

/// With `settings`, the network's config, as it is: a Resolver naming only
/// a name server that doesn't answer turns `network/resolvable` false,
/// saying which, and putting `settings` back, in full, turns it true
/// again.
pub(super) fn resolvable_follows(
    client: &mut store::client::Client,
    settings: &str,
) -> std::result::Result<(), String> {
    const SILENT: &str = "10.0.2.99";
    let mut documents: Vec<&str> = settings
        .split("---\n")
        .filter(|document| !document.trim().is_empty() && !document.contains("kind: Resolver"))
        .collect();
    let resolver = format!(
        "api:\n  namespace: network\n  kind: Resolver\n  version: v1\n  facet: configuration\nspec:\n  nameservers:\n    - {SILENT}\n"
    );
    documents.push(&resolver);
    let silent = documents.join("---\n");
    let resolvable = |client: &mut store::client::Client,
                      wanted: bool,
                      reason: &str|
     -> std::result::Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let conditions = client
                .conditions(Some("network"))
                .map_err(|err| format!("reading the network's conditions through api: {err}"))?;
            let found = conditions.iter().find(|c| c.name == "resolvable");
            if found.is_some_and(|c| c.status == wanted && c.reason.contains(reason)) {
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "network/resolvable didn't turn {wanted} ({reason:?}) in time: {found:?}"
                ));
            }
            thread::sleep(Duration::from_millis(250));
        }
    };
    match client.apply(&silent) {
        Ok((true, _)) => {}
        other => return Err(format!("applying a Resolver naming {SILENT} got {other:?}")),
    }
    resolvable(client, false, &format!("{SILENT} doesn't"))?;
    // Back as it was, in full: the Resolver it hadn't is deleted.
    let current = client
        .config(None)
        .map_err(|err| format!("reading the config through api: {err}"))?;
    let back = config::replacing(&current, settings)?;
    match client.apply_with_parent(&back, None, &current) {
        Ok((true, _)) => {}
        other => return Err(format!("putting the network's config back got {other:?}")),
    }
    resolvable(client, true, "")
}
