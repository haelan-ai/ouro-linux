// SPDX-License-Identifier: MPL-2.0

//! Test program for the store over its socket.
//!
//! Connects to stored, creates a record, watches it from a second
//! connection, updates it, and checks that an update from an old version is
//! refused. Then it changes inputs of the mirror controller and checks that
//! its outputs follow, and that it can neither write nor claim them. It prints each step, and `cargo xtask run` checks for
//! them. Then it waits to be stopped at shutdown, so init doesn't run it
//! again.

use std::{
    fmt::Display,
    net::{ToSocketAddrs, UdpSocket},
    process, thread,
    time::{Duration, Instant, SystemTime},
};

use store::{
    Collection, Error, Event, Key, Phase, SOCKET,
    client::{self, Client},
};

/// How long to wait for stored to start listening, and for the mirror
/// controller to catch up with a change.
const TIMEOUT: Duration = Duration::from_secs(1);

fn main() {
    // Run from memory, to see IMA refuse it: it must never get this far,
    // but if it does, it does nothing.
    if std::env::var_os("CLIENT_FROM_MEMORY").is_some() {
        process::exit(0);
    }
    let key = Key::new("fixture", "fixture.Note.v1", "first");
    let notes = Collection::new("fixture", "fixture.Note.v1");
    let inputs = Collection::new("fixture", "fixture.Input.v1");
    let outputs = Collection::new("fixture", "fixture.Output.v1");

    let mut writer = connect();
    check(
        "claiming",
        writer
            .claim_described(
                std::slice::from_ref(&notes),
                &const {
                    config::schema::Described::new(
                        "fixture.Note.v1",
                        "a note the client writes as it checks the node, the last one done",
                        &[],
                    )
                }
                .published(&[], &[]),
            )
            .and_then(|()| {
                writer.claim_described(
                    std::slice::from_ref(&inputs),
                    &const {
                        config::schema::Described::new(
                            "fixture.Input.v1",
                            "an input the client writes for the mirror fixture to copy",
                            &[],
                        )
                    }
                    .published(&[], &[]),
                )
            }),
    );
    let v1 = check(
        "creating",
        writer.create(key.clone(), store::Written::sent(b"up".to_vec())),
    );
    println!("client: created {} at version {}", v1.key, v1.version);

    let mut watch = check("watching", connect().watch(&notes));
    match check("reading the snapshot", watch.next_event()) {
        Event::Snapshot(records) if records == [v1.clone()] => {
            println!("client: watch began with {}", v1.key);
        }
        other => fail("reading the snapshot", format!("got {other:?}")),
    }

    let v2 = check(
        "updating",
        writer.update(&key, v1.version, store::Written::sent(b"down".to_vec())),
    );
    println!("client: updated {} to version {}", v2.key, v2.version);

    match check("reading the update", watch.next_event()) {
        Event::Updated(record) if record == v2 => {
            println!("client: watch saw version {}", record.version);
        }
        other => fail("reading the update", format!("got {other:?}")),
    }

    match writer.update(&key, v1.version, store::Written::sent(b"up".to_vec())) {
        Err(client::Error::Store(err @ Error::Conflict { .. })) => {
            println!("client: update from version {} refused: {err}", v1.version);
        }
        other => fail("updating from an old version", format!("got {other:?}")),
    }

    // The mirror controller: its output follows each change to its input.
    let input = Key::new("fixture", "fixture.Input.v1", "greeting");
    let output = Key::new("fixture", "fixture.Output.v1", "greeting");

    check(
        "creating the input",
        writer.create(input.clone(), store::Written::sent(b"hello".to_vec())),
    );
    wait_for(&mut writer, &output, Some(b"HELLO"));
    println!("client: mirror wrote HELLO");

    // Read it again first: mirror's finalizer moved its version on.
    let hello = current(&mut writer, &input);
    check(
        "updating the input",
        writer.update(
            &input,
            hello.version,
            store::Written::sent(b"goodbye".to_vec()),
        ),
    );
    wait_for(&mut writer, &output, Some(b"GOODBYE"));
    println!("client: mirror wrote GOODBYE");

    // mirror holds a finalizer on the input, so deleting it waits for
    // mirror to remove the output first.
    let mut inputs_watch = check("watching the inputs", connect().watch(&inputs));
    // Its snapshot first: once it has come, the watch is in place, so it
    // sees the delete that follows.
    match check("watching the inputs", inputs_watch.next_event()) {
        Event::Snapshot(_) => {}
        other => fail("watching the inputs", format!("began with {other:?}")),
    }
    // mirror puts its finalizer on the input when it first sees it, which
    // can be just after its output appears: wait for it.
    let deadline = Instant::now() + TIMEOUT;
    let goodbye = loop {
        let now = current(&mut writer, &input);
        if !now.finalizers.is_empty() {
            break now;
        }
        if Instant::now() >= deadline {
            fail("waiting for mirror's finalizer", format!("{now:?}"));
        }
        thread::sleep(Duration::from_millis(10));
    };
    check("deleting the input", writer.delete(&input, goodbye.version));
    loop {
        match check("watching the input go", inputs_watch.next_event()) {
            Event::Updated(r) if r.key == input && r.phase == Phase::Deleting => {
                println!(
                    "client: input is deleting, held by {}",
                    r.finalizers.join(", ")
                );
            }
            Event::Deleted(r) if r.key == input => break,
            _ => {}
        }
    }
    match check("reading the output", writer.get(&output)) {
        None => println!("client: input deleted after mirror removed its output"),
        Some(r) => fail(
            "deleting the input",
            format!("the output outlived it: {r:?}"),
        ),
    }

    // The outputs are mirror's alone.
    match writer.create(output.clone(), store::Written::sent(b"forged".to_vec())) {
        Err(client::Error::Store(err @ Error::Unclaimed(_))) => {
            println!("client: writing mirror's output refused: {err}");
        }
        other => fail("writing mirror's output", format!("got {other:?}")),
    }
    // Mirror's type: no declaration of the client's names it, so the
    // store refuses the claim before it asks who holds it.
    match writer.claim_described(
        &[outputs],
        &const {
            config::schema::Described::new(
                "fixture.Output.v1",
                "the mirror fixture's copy of an input",
                &[],
            )
        }
        .published(&[], &[]),
    ) {
        Err(err)
            if err
                .to_string()
                .contains("no declaration of that user names it") =>
        {
            println!("client: claiming mirror's output refused: {err}");
        }
        other => fail("claiming mirror's output", format!("got {other:?}")),
    }

    // The storage plugin publishes the test disk.
    let disk = Key::new("storage", "storage.Disk.v1.state", "vda");
    let deadline = Instant::now() + TIMEOUT;
    let vda = loop {
        if let Some(vda) = check("reading the disk", writer.get(&disk)) {
            break vda;
        }
        if Instant::now() >= deadline {
            fail("reading the disk", format!("{disk} never appeared"));
        }
        thread::sleep(Duration::from_millis(10));
    };
    let read = store::Read::of(&vda.spec);
    let size = read.get("size").map(|size| format!("size={size}"));
    println!(
        "client: storage published vda, {}",
        size.as_deref().unwrap_or("no size")
    );
    let names: Vec<String> = read
        .fields()
        .into_iter()
        .filter(|(name, _)| ["path", "by-id", "by-path"].contains(&name.as_str()))
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    let platform = names
        .iter()
        .any(|name| name.starts_with("by-path=platform-"));
    if names.starts_with(&[
        "path=/dev/vda".to_owned(),
        "by-id=virtio-test-disk".to_owned(),
    ]) && platform
    {
        println!("client: vda is /dev/vda, by-id virtio-test-disk, with a by-path name");
        let link = "/dev/disk/by-id/virtio-test-disk";
        match std::fs::canonicalize(link) {
            Ok(path) if path == std::path::Path::new("/dev/vda") => {
                println!("client: {link} leads to /dev/vda");
            }
            other => fail("following the by-id link", format!("got {other:?}")),
        }
    } else {
        fail("naming the disk", format!("got {names:?}"));
    }

    // Partitions: the test disk is a GPT with a FAT boot partition and a
    // state partition, which the volume plugin encrypts with LUKS2 and
    // opens, each published with its table's and its filesystem's names,
    // and linked under /dev/disk as udev would.
    let state_key = Key::new("storage", "storage.Partition.v1.state", "vda2");
    let volume_key = Key::new("storage", "storage.Volume.v1.state", "state");
    let deadline = Instant::now() + Duration::from_secs(15);
    let (state, volume) = loop {
        let state = check("reading the partitions", writer.get(&state_key));
        let volume = check("reading the volumes", writer.get(&volume_key));
        if let (Some(state), Some(volume)) = (state, volume)
            && holds(&state.spec, &[("filesystem", "crypto_LUKS")])
        {
            break (state, volume);
        }
        if Instant::now() >= deadline {
            fail(
                "reading the partitions",
                format!("{state_key} never showed LUKS2, or {volume_key} never appeared"),
            );
        }
        thread::sleep(Duration::from_millis(10));
    };
    let boot = current(
        &mut writer,
        &Key::new("storage", "storage.Partition.v1.state", "vda1"),
    );
    let has = |record: &store::Record, wanted: &[(&str, &str)]| holds(&record.spec, wanted);
    let state_ok = has(
        &state,
        &[("partlabel", "state"), ("filesystem", "crypto_LUKS")],
    ) && has(&volume, &[("partition", "vda2"), ("encryption", "luks2")]);
    let boot_ok = has(
        &boot,
        &[
            ("partlabel", "boot"),
            ("parttype", "c12a7328-f81f-11d2-ba4b-00a0c93ec93b"),
            ("filesystem", "vfat"),
            ("uuid", "1234-ABCD"),
            ("label", "BOOT"),
        ],
    );
    // Each disk's partitions have GUIDs of their own, new at install: the
    // boot partition's link, by the one the storage plugin read.
    let boot_partuuid = store::Read::of(&boot.spec)
        .get("partuuid")
        .unwrap_or_default()
        .to_owned();
    let by_partuuid = format!("/dev/disk/by-partuuid/{boot_partuuid}");
    let links = [
        ("/dev/disk/by-partlabel/state", "/dev/vda2"),
        ("/dev/disk/by-partlabel/boot", "/dev/vda1"),
        (by_partuuid.as_str(), "/dev/vda1"),
    ];
    let linked = links.iter().all(|(link, device)| {
        std::fs::canonicalize(link).is_ok_and(|path| path == std::path::Path::new(device))
    });
    if state_ok && boot_ok && linked {
        println!(
            "client: vda is a GPT: vda1 is boot, FAT labeled BOOT; vda2 is state, encrypted with LUKS2 and open as a volume; both linked under /dev/disk"
        );
    } else {
        fail(
            "reading the partitions",
            format!("state {state:?}, boot {boot:?}, linked {linked}"),
        );
    }

    // Extensions: the image pins the fixture extension, which the test
    // disk holds in extensions-a; the volume plugin opens it through
    // dm-verity and mounts it read-only.
    let extension = wait_for_value_within(
        &mut writer,
        &Key::new("storage", "storage.Extension.v1.state", "fixture"),
        "mount",
        "/extensions/fixture",
        Duration::from_secs(15),
    );
    let partition = line(&extension, "partition");
    let read = std::fs::read_to_string("/extensions/fixture/share/check");
    let written = std::fs::OpenOptions::new()
        .write(true)
        .open("/extensions/fixture/share/check");
    match (&read, &written) {
        (Ok(text), Err(err))
            if partition == "partition=extensions-a"
                && text == "fixture: read through dm-verity\n"
                && err.kind() == std::io::ErrorKind::ReadOnlyFilesystem =>
        {
            println!(
                "client: the fixture extension is mounted at /extensions/fixture from extensions-a through dm-verity; it reads back, and writing there is refused"
            );
        }
        _ => fail(
            "reading the fixture extension",
            format!("{extension:?}: read {read:?}, opened to write {written:?}"),
        ),
    }

    // Slots: the boot plugin makes slot A a boot entry, first in BootOrder.
    // This boot came from the fallback, since a new disk has no entries;
    // the fallback is the committed slot's copy, so slot A is the one
    // booted.
    let slot = Key::new("boot", "boot.Slot.v1.state", "A");
    let a = wait_for_value_within(
        &mut writer,
        &slot,
        "committed",
        "true",
        Duration::from_secs(5),
    );
    if line(&a, "booted") == "booted=true" && line(&a, "file") == "file=\\EFI\\NODE\\A.EFI" {
        println!(
            "client: slot A is committed and booted, with {}; this boot came from the fallback, its copy",
            line(&a, "entry").trim_start_matches("entry=")
        );
    } else {
        fail("reading the slots", format!("{a:?}"));
    }

    // The network plugin publishes each link and address, and applies the
    // settings the config program wrote: lo up, and eth0 up with DHCP,
    // whose lease gives eth0 its address. lo gets 127.0.0.1 from the kernel
    // once it's up.
    let eth0 = Key::new("network", "network.Link.v1.state", "eth0");
    let lo = Key::new("network", "network.Link.v1.state", "lo");
    let up = wait_for_value(&mut writer, &eth0, "up", "true");
    println!("client: network published eth0, {}", line(&up, "mac"));
    wait_for_value(&mut writer, &lo, "up", "true");
    println!("client: network published lo");
    println!("client: eth0 is up");

    let lease = Key::new("network", "network.Lease.v1.state", "eth0");
    let leased = wait_for_value_within(
        &mut writer,
        &lease,
        "address",
        "10.0.2.15/24",
        Duration::from_secs(5),
    );
    println!(
        "client: eth0 leased 10.0.2.15/24, {}",
        line(&leased, "router")
    );

    let address_state = |id: &str| Key::new("network", "network.Address.v1.state", id);
    wait_for(
        &mut writer,
        &address_state("eth0:10.0.2.15/24"),
        Some(b"link: eth0\naddress: 10.0.2.15/24\nsource: network/network.Lease.v1.state/eth0\n"),
    );
    wait_for(
        &mut writer,
        &address_state("lo:127.0.0.1/8"),
        Some(b"link: lo\naddress: 127.0.0.1/8\nsource: kernel\n"),
    );
    println!("client: network published eth0:10.0.2.15/24 and lo:127.0.0.1/8");
    // Each traces back to what caused it: the leased address to the lease,
    // the lease to the Link document that asked for DHCP, the Link's state
    // to the same document.
    let lease = current(
        &mut writer,
        &Key::new("network", "network.Lease.v1.state", "eth0"),
    );
    let eth0_state = current(
        &mut writer,
        &Key::new("network", "network.Link.v1.state", "eth0"),
    );
    if line(&lease, "source") == "source=network/network.Link.v1.configuration/eth0"
        && line(&eth0_state, "source") == "source=network/network.Link.v1.configuration/eth0"
    {
        println!(
            "client: eth0:10.0.2.15/24 traces to its lease, and the lease to network.Link.v1.configuration/eth0"
        );
    } else {
        fail(
            "tracing the address",
            format!("lease {lease:?}, link {eth0_state:?}"),
        );
    }
    // The network's rule holds against the applied config, and says so.
    let reachable = Key::new("network", "network.Rule.v1.condition", "reachable");
    wait_for(
        &mut writer,
        &reachable,
        Some(b"holds: true\nsource: network/network.Rule.v1.definition/reachable\n"),
    );
    println!("client: the network's rule reachable holds");

    // Each kind's schema is published beside it, so a client builds and
    // checks documents from the plugin's own schema.
    let schema = current(
        &mut writer,
        &Key::new("network", "network.Link.v1.configuration.schema", "default"),
    );
    // Its mtu field, by its keys: an integer from 68, to at least 65536,
    // loopback's.
    let text = String::from_utf8_lossy(&schema.spec);
    let mtu = config::yaml::parse(&text)
        .ok()
        .and_then(|mut documents| documents.pop())
        .and_then(|(_, document)| match document.get("fields") {
            Some(config::yaml::Value::List(fields)) => fields
                .iter()
                .find(|field| {
                    field.get("name").and_then(config::yaml::Value::as_str) == Some("mtu")
                })
                .cloned(),
            _ => None,
        });
    let key = |name: &str| {
        mtu.as_ref()
            .and_then(|field| field.get(name))
            .and_then(config::yaml::Value::as_str)
            .map(str::to_owned)
    };
    let most = key("max").and_then(|max| max.parse::<u64>().ok());
    if key("type").as_deref() == Some("integer")
        && key("min").as_deref() == Some("68")
        && most.is_some_and(|most| most >= 65536)
    {
        println!(
            "client: network published the Link schema, mtu 68 to {}",
            most.unwrap_or_default()
        );
    } else {
        fail("reading the Link schema", format!("got {text:?}"));
    }

    // Network settings change only through config: a document the network
    // plugin rejects changes nothing, and the client gets the reason.
    let (committed, verdicts) = check(
        "applying a bad link",
        writer.apply(&format!("{LO}---\n{ETH0}  up: maybe\n")),
    );
    match verdicts.iter().find_map(|v| v.rejection.as_deref()) {
        Some(why) if !committed => println!("client: config rejected: {why}"),
        _ => fail("applying a bad link", format!("got {verdicts:?}")),
    }

    // An MTU, a second address and a route, applied through config: the
    // address and the route are documents of their own that name their
    // link, and the route leaves the link to the kernel. The config reads
    // back as the node holds it, and applying the settings without them
    // takes them back out.
    apply_settings(
        &mut writer,
        &format!(
            "{LO}---\n{ETH0}  up: true\n  mtu: 1400\n  dhcp: true\n---\n{ADDRESS}---\n{ROUTE}"
        ),
    );
    println!("client: applied an MTU, an address and a route through config");
    wait_for_value(&mut writer, &eth0, "mtu", "1400");
    println!("client: eth0's MTU is 1400, from config");
    wait_for(
        &mut writer,
        &address_state("eth0:10.0.2.99/24"),
        Some(b"link: eth0\naddress: 10.0.2.99/24\nsource: network/network.Address.v1.configuration/lan\n"),
    );
    println!("client: eth0:10.0.2.99/24 is on the link, from its own document");
    let route = Key::new(
        "network",
        "network.Route.v1.state",
        "198.51.100.0/24:10.0.2.2",
    );
    wait_for(
        &mut writer,
        &route,
        Some(b"to: 198.51.100.0/24\nvia: 10.0.2.2\nlink: eth0\nsource: network/network.Route.v1.configuration/documentation\n"),
    );
    println!("client: 198.51.100.0/24 goes through 10.0.2.2 on eth0, the link the kernel picked");

    let config = check("reading the config back", writer.config(Some("network")));
    let documents = check("reading the config back", config::parse(&config));
    let ids: Vec<String> = documents.iter().map(config::Document::id).collect();
    let expected = [
        "network.Address.v1.configuration/lan",
        "network.Link.v1.configuration/eth0",
        "network.Link.v1.configuration/lo",
        "network.Route.v1.configuration/documentation",
    ];
    if config.contains("10.0.2.99/24") && ids == expected {
        println!("client: the config reads back as {}", ids.join(", "));
    } else {
        fail("reading the config back", format!("got {config:?}"));
    }

    apply_settings(&mut writer, SOURCE_SETTINGS);
    wait_for(&mut writer, &address_state("eth0:10.0.2.99/24"), None);
    wait_for(&mut writer, &route, None);
    println!("client: the address and the route were taken back out");

    // The default route, from the lease. 192.0.2.1, a documentation
    // address, is outside eth0's subnet, so the kernel finds a way to it
    // only through the default route: connecting a UDP socket asks the
    // kernel for the route without sending anything.
    let route = Key::new("network", "network.Route.v1.state", "default:10.0.2.2");
    let leased_route: &[u8] =
        b"to: default\nvia: 10.0.2.2\nlink: eth0\nsource: network/network.Lease.v1.state/eth0\n";
    wait_for(&mut writer, &route, Some(leased_route));
    wait_for(
        &mut writer,
        &Key::new("network", "network.Route.v1.state", "10.0.2.0/24:eth0"),
        Some(b"to: 10.0.2.0/24\nlink: eth0\nsource: kernel\n"),
    );
    println!("client: network published default:10.0.2.2 and 10.0.2.0/24:eth0");
    let probe = check("opening a socket", UdpSocket::bind("0.0.0.0:0"));
    check("finding a route to 192.0.2.1", probe.connect("192.0.2.1:9"));
    let from = check("reading the route's source", probe.local_addr());
    println!(
        "client: the default route reaches 192.0.2.1 from {}",
        from.ip()
    );

    // DNS: point the resolver at the test name server on the machine, and
    // look its one name up the way any program would, through the C
    // library and /etc/resolv.conf.
    let resolver_state = Key::new("network", "network.Resolver.v1.state", "default");
    wait_for_value(&mut writer, &resolver_state, "nameservers", "10.0.2.3");
    println!("client: resolv.conf has the lease's name server, 10.0.2.3");

    // Turning DHCP off alone would leave the node with no address and no
    // way out, unreachable: the network's rules refuse it.
    let (committed, verdicts) = check(
        "turning DHCP off alone",
        writer.apply(&format!("{LO}---\n{ETH0}  up: true\n")),
    );
    match verdicts.iter().find_map(|v| v.rejection.as_deref()) {
        Some(why) if !committed => println!("client: config rejected: {why}"),
        _ => fail("turning DHCP off alone", format!("got {verdicts:?}")),
    }

    // Turning it off with a static address and default route in the same
    // apply passes, and ending the lease takes back what it gave: its
    // address, its default route, which config's takes over, and its name
    // server. Turning DHCP on again gets a new lease.
    apply_settings(
        &mut writer,
        &format!("{LO}---\n{ETH0}  up: true\n---\n{ADDRESS}---\n{DEFAULT_ROUTE}"),
    );
    let lease = Key::new("network", "network.Lease.v1.state", "eth0");
    wait_for_within(&mut writer, &lease, None, Duration::from_secs(5));
    wait_for(&mut writer, &address_state("eth0:10.0.2.15/24"), None);
    wait_for(
        &mut writer,
        &route,
        Some(b"to: default\nvia: 10.0.2.2\nlink: eth0\nsource: network/network.Route.v1.configuration/default\n"),
    );
    wait_for(&mut writer, &resolver_state, None);
    println!("client: the ended lease's address, route and name server were taken back out");
    apply_settings(&mut writer, SOURCE_SETTINGS);
    wait_for_within(
        &mut writer,
        &route,
        Some(leased_route),
        Duration::from_secs(15),
    );
    println!("client: a new lease brought them back");

    // The hostname: the lease's, until config sets one, and the lease's
    // again once config drops it. The kernel holds it.
    let hostname = Key::new("network", "network.Hostname.v1.state", "default");
    wait_for_lines(
        &mut writer,
        &hostname,
        &[
            ("hostname", "node0"),
            ("source", "network/network.Lease.v1.state/eth0"),
        ],
        TIMEOUT,
    );
    println!(
        "client: the hostname is {}, from the lease",
        kernel_hostname()
    );
    apply_settings(&mut writer, &format!("{SOURCE_SETTINGS}---\n{HOSTNAME}"));
    wait_for_lines(
        &mut writer,
        &hostname,
        &[
            ("hostname", "node1"),
            (
                "source",
                "network/network.Hostname.v1.configuration/default",
            ),
        ],
        TIMEOUT,
    );
    println!("client: the hostname is {}, from config", kernel_hostname());
    apply_settings(&mut writer, SOURCE_SETTINGS);
    wait_for_lines(
        &mut writer,
        &hostname,
        &[
            ("hostname", "node0"),
            ("source", "network/network.Lease.v1.state/eth0"),
        ],
        TIMEOUT,
    );
    println!(
        "client: the hostname is {} again without config",
        kernel_hostname()
    );

    // The node resolves its own name through /etc/hosts, short and in the
    // lease's domain, without asking a server.
    wait_for_value(&mut writer, &resolver_state, "search", "lan.test");
    for name in ["node0", "node0.lan.test"] {
        let found: Vec<_> =
            check("looking up the node's name", (name, 80).to_socket_addrs()).collect();
        match found.first() {
            Some(address) if address.ip().to_string() == "10.0.2.15" => {}
            other => fail(
                "looking up the node's name",
                format!("{name}: got {other:?}"),
            ),
        }
    }
    println!("client: node0 and node0.lan.test resolve to 10.0.2.15 through /etc/hosts");
    apply_settings(&mut writer, &format!("{SOURCE_SETTINGS}---\n{RESOLVER}"));
    wait_for(
        &mut writer,
        &resolver_state,
        Some(b"nameservers:\n  - 127.0.0.54\nsearch:\n  - test\nsource: network/network.Resolver.v1.configuration/default\n"),
    );
    let resolved: Vec<_> =
        check("looking up node.test", ("node.test", 80).to_socket_addrs()).collect();
    match resolved.first() {
        Some(address) if address.ip().to_string() == "10.1.2.3" => {
            println!("client: resolved node.test to 10.1.2.3 through the resolver");
        }
        other => fail("looking up node.test", format!("got {other:?}")),
    }
    // The lookup went through the node's own resolver, which says so.
    wait_for_value(
        &mut writer,
        &Key::new("network", "network.Lookup.v1.telemetry", "node.test"),
        "said",
        "answered",
    );
    println!("client: the node's resolver passed node.test on, and says it was answered");
    let resolved: Vec<_> = check("looking up node", ("node", 80).to_socket_addrs()).collect();
    match resolved.first() {
        Some(address) if address.ip().to_string() == "10.1.2.3" => {
            println!("client: resolved node to 10.1.2.3 through the search domain test");
        }
        other => fail("looking up node", format!("got {other:?}")),
    }

    // Time: the time server on the machine runs 30 s ahead. Pointed at it,
    // the time plugin steps the clock forward, then, polling again, finds
    // it within 128 ms and marks it synchronized.
    let sync = Key::new("time", "time.Sync.v1.state", "default");
    // Run again after a failure further on (init restarts it), it finds
    // the clock already stepped by its run before: that run's step is the
    // one shown, and the first failure is what to read.
    let stepped = check("reading the clock's state", writer.get(&sync))
        .is_some_and(|state| holds(&state.spec, &[("synced", "1"), ("server", "127.0.0.123")]));
    let before = SystemTime::now();
    apply_settings(&mut writer, TIME_SYNC);
    let deadline = Instant::now() + Duration::from_secs(30);
    let synced = loop {
        let now = check("reading the clock's state", writer.get(&sync));
        let done = now
            .as_ref()
            .is_some_and(|state| holds(&state.spec, &[("synced", "1"), ("server", "127.0.0.123")]));
        match now {
            Some(state) if done => break state,
            _ if Instant::now() >= deadline => fail(
                "syncing the clock",
                format!("{sync} never synced to 127.0.0.123"),
            ),
            _ => thread::sleep(Duration::from_millis(50)),
        }
    };
    let moved = SystemTime::now().duration_since(before).unwrap_or_default();
    let offset: f64 = line(&synced, "offset")
        .trim_start_matches("offset=")
        .parse()
        .unwrap_or(f64::MAX);
    if (stepped || moved >= Duration::from_secs(29))
        && offset.abs() < 0.128
        && holds(&synced.spec, &[("server", "127.0.0.123")])
    {
        println!(
            "client: the clock stepped 30 s forward to 127.0.0.123's time and is synchronized"
        );
    } else {
        fail(
            "syncing the clock",
            format!(
                "moved {moved:?}, state {:?}",
                String::from_utf8_lossy(&synced.spec)
            ),
        );
    }

    // Expressions: a hostname read from the disk's size. A reference to
    // nothing there yet is accepted and waits, named by `config/expanded`;
    // one that works is expanded, and the config reads back as written.
    let missing = HOSTNAME_FROM_DISK.replace("vda#", "vdz#");
    apply_settings(&mut writer, &format!("{SOURCE_SETTINGS}---\n{missing}"));
    let waiting = wait_for_condition(
        &mut writer,
        "config",
        "expanded",
        false,
        Duration::from_secs(5),
    );
    if waiting
        .reason
        .contains("storage.Disk.v1.state/vdz is not there")
    {
        println!(
            "client: a reference to nothing yet waits: {}",
            waiting.reason
        );
    } else {
        fail("holding a missing reference", format!("{waiting:?}"));
    }
    apply_settings(
        &mut writer,
        &format!("{SOURCE_SETTINGS}---\n{HOSTNAME_FROM_DISK}"),
    );
    let hostname = Key::new("network", "network.Hostname.v1.state", "default");
    wait_for_lines(
        &mut writer,
        &hostname,
        &[
            ("hostname", "node-805306368"),
            (
                "source",
                "network/network.Hostname.v1.configuration/default",
            ),
        ],
        TIMEOUT,
    );
    let config = check("reading the config back", writer.config(Some("network")));
    let expanded = current(
        &mut writer,
        &Key::new(
            "network",
            &store::configuration::expanded_type("network"),
            "network.Hostname.v1.configuration",
        ),
    );
    if config.contains("node-${storage.Disk.v1.state/vda#size}")
        && expanded_value(&expanded.spec, "hostname").as_deref() == Some("node-805306368")
    {
        println!(
            "client: the hostname is {}, from the disk, and the config keeps the expression",
            kernel_hostname()
        );
    } else {
        fail(
            "expanding the hostname",
            format!("config {config:?}, expanded {expanded:?}"),
        );
    }

    // Programs: each one init keeps running is published from init's
    // status files. orphans settles after three restarts or so: it reads
    // the count as it starts, which can be just before init writes it.
    let orphans = Key::new("node", "node.Program.v1.state", "orphans");
    let deadline = Instant::now() + Duration::from_secs(10);
    let settled = loop {
        let now = current(&mut writer, &orphans);
        let restarts: u32 = line(&now, "restarts")
            .trim_start_matches("restarts=")
            .parse()
            .unwrap_or(0);
        if restarts >= 3 && line(&now, "state") == "state=running" {
            break now;
        }
        if Instant::now() >= deadline {
            fail(
                "reading the programs",
                format!("orphans never settled: {now:?}"),
            );
        }
        thread::sleep(Duration::from_millis(50));
    };
    let network = current(
        &mut writer,
        &Key::new("node", "node.Program.v1.state", "network"),
    );
    let running = line(&network, "state") == "state=running"
        && line(&network, "program") == "program=/bin/plugins/network";
    // Each start of orphans published its state, which went with it: the
    // one there now is the start that stayed up's, which read three
    // restarts or more as it started (init may count one more after).
    let key = Key::new("fixture", "fixture.Start.v1.state", "orphans");
    let started = |start: &store::Record| {
        line(start, "start")
            .trim_start_matches("start=")
            .parse::<u32>()
            .ok()
            .filter(|n| *n >= 3)
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let start = loop {
        let now = check("reading", writer.get(&key));
        if now.as_ref().and_then(started).is_some() || Instant::now() >= deadline {
            break now;
        }
        thread::sleep(Duration::from_millis(50));
    };
    let Some(restarts) = start.as_ref().and_then(started) else {
        fail(
            "reading a restarted program's state",
            format!("orphans settled, and its state is {start:?}"),
        );
    };
    println!("client: a restarted program's state came back: orphans' is its start {restarts}'s");
    if running && line(&settled, "exit") == "exit=exit 0" {
        println!(
            "client: init's programs are published: network is running, orphans settled after restarts"
        );
    } else {
        fail(
            "reading the programs",
            format!("network {network:?}, orphans {settled:?}"),
        );
    }

    // Systems: each with its layer and its programs, storage's two among
    // them.
    let storage = current(
        &mut writer,
        &Key::new("node", "node.System.v1.state", "storage"),
    );
    let trust = current(
        &mut writer,
        &Key::new("node", "node.System.v1.state", "trust"),
    );
    if line(&storage, "layer") == "layer=machine"
        && line(&storage, "programs") == "programs=devices,volumes"
        && line(&trust, "layer") == "layer=security"
    {
        println!(
            "client: the systems are published by layer: storage, with devices and volumes, in machine; trust in security"
        );
    } else {
        fail(
            "reading the systems",
            format!("storage {storage:?}, trust {trust:?}"),
        );
    }

    // Processes: every process but kernel threads, each linked from its
    // program by PID. The network's is a child of init; kthreadd, PID 2,
    // is a kernel thread and left out.
    let pid = line(&network, "pid").trim_start_matches("pid=").to_owned();
    let process = Key::new("kernel", "kernel.Process.v1.state", &pid);
    let deadline = Instant::now() + Duration::from_secs(5);
    let found = loop {
        if let Some(found) = check("reading the processes", writer.get(&process)) {
            break found;
        }
        if Instant::now() >= deadline {
            fail("reading the processes", format!("{process} never appeared"));
        }
        thread::sleep(Duration::from_millis(50));
    };
    let kernel = Key::new("kernel", "kernel.Process.v1.state", "2");
    let kernel_left_out = check("reading the processes", writer.get(&kernel)).is_none();
    if line(&found, "command") == "command=/bin/plugins/network"
        && line(&found, "parent") == "parent=1"
        && kernel_left_out
    {
        println!(
            "client: process {pid} is /bin/plugins/network, a child of init, and kernel threads are left out"
        );
    } else {
        fail(
            "reading the processes",
            format!("{found:?}, kernel thread left out: {kernel_left_out}"),
        );
    }

    // Rootless: init alone runs as root; every program it starts runs as
    // its own user.
    let processes = check(
        "reading the processes",
        writer.list(&Collection::new("kernel", "kernel.Process.v1.state")),
    );
    let root: Vec<String> = processes
        .iter()
        .filter(|process| process.key.id != "1")
        .filter(|process| holds(&process.spec, &[("user", "0"), ("parent", "1")]))
        .map(|process| {
            store::Read::of(&process.spec)
                .get("command")
                .unwrap_or("?")
                .to_owned()
        })
        .collect();
    if root.is_empty() {
        println!(
            "client: init alone runs as root: its {} programs run as their own users",
            processes
                .iter()
                .filter(|p| holds(&p.spec, &[("parent", "1")]))
                .count()
        );
    } else {
        fail("running rootless", format!("these run as root: {root:?}"));
    }

    // A program an extension carries: init starts it from the fixture
    // extension, as the user its stamp gave it, which the signed image
    // declares.
    let declared = std::fs::read_to_string("/etc/plugins/resident.yaml").unwrap_or_default();
    let user = declared
        .lines()
        .find_map(|line| line.strip_prefix("user: "))
        .unwrap_or("none")
        .trim()
        .to_owned();
    let resident = wait_for_value_within(
        &mut writer,
        &Key::new("node", "node.Program.v1.state", "resident"),
        "state",
        "running",
        Duration::from_secs(15),
    );
    let pid = line(&resident, "pid").trim_start_matches("pid=").to_owned();
    let process = wait_for_value_within(
        &mut writer,
        &Key::new("kernel", "kernel.Process.v1.state", &pid),
        "user",
        &user,
        Duration::from_secs(5),
    );
    if line(&resident, "extension") == "extension=fixture"
        && line(&resident, "program") == "program=/extensions/fixture/bin/resident"
    {
        println!(
            "client: init started resident from the fixture extension, as the user its stamp declares ({user})"
        );
    } else {
        fail(
            "reading the extension's program",
            format!("{resident:?}, {process:?}"),
        );
    }

    // A process started now appears, through the kernel's process events,
    // and goes once it ends.
    let mut child = check(
        "starting a process",
        std::process::Command::new("/bin/orphans")
            .args(["child", "100"])
            .spawn(),
    );
    let spawned = Key::new("kernel", "kernel.Process.v1.state", &child.id().to_string());
    let deadline = Instant::now() + Duration::from_secs(5);
    let appeared = loop {
        if let Some(found) = check("reading the processes", writer.get(&spawned)) {
            break found;
        }
        if Instant::now() >= deadline {
            fail("reading the processes", format!("{spawned} never appeared"));
        }
        thread::sleep(Duration::from_millis(50));
    };
    check("stopping the process", child.kill());
    check("reaping the process", child.wait());
    wait_for_within(&mut writer, &spawned, None, Duration::from_secs(5));
    println!(
        "client: a new process appeared as {}, {}, and went once it ended",
        line(&appeared, "command").trim_start_matches("command="),
        line(&appeared, "arguments").trim_start_matches("arguments=")
    );

    // Readiness: with the network online and resolvable, the clock
    // synchronized and every program running, every condition holds, so the
    // node is ready.
    // Conditions are the namespaces' own status, not records in them.
    wait_for_condition(&mut writer, "node", "ready", true, Duration::from_secs(5));
    let conditions = check("reading the conditions", writer.conditions(None));
    let held: Vec<String> = [
        ("network", "online"),
        ("network", "resolvable"),
        ("node", "running"),
        ("time", "synchronized"),
    ]
    .iter()
    .filter(|(namespace, name)| {
        conditions
            .iter()
            .any(|c| c.namespace == *namespace && c.name == *name && c.status)
    })
    .map(|(namespace, name)| format!("{namespace}/{name}"))
    .collect();
    let types = check(
        "listing the old conditions",
        writer.list(&Collection::new("node", "node.Condition.v1.state")),
    );
    if types.is_empty() {
        println!("client: the node is ready: {}", held.join(", "));
    } else {
        fail(
            "reading the conditions",
            format!("condition records remain: {types:?}"),
        );
    }

    // The host changes the machine from outside: QEMU cuts eth0's carrier
    // and grows the test disk to 1 GiB. The plugins hear it from the
    // kernel, with no record changed in the store, and the state follows.
    println!("client: waiting for the host to change the machine");
    let slow = Duration::from_secs(2);
    // The host checks the API's boundary from outside before it changes
    // anything, which takes as long as those checks do: wait for it.
    let host = Duration::from_secs(180);
    wait_for_value_within(&mut writer, &eth0, "carrier", "0", host);
    println!("client: eth0 lost its carrier");
    let not_ready = wait_for_condition(&mut writer, "node", "ready", false, slow);
    println!("client: the node is not ready: {}", not_ready.reason);
    wait_for_value_within(&mut writer, &disk, "size", "1073741824", slow);
    println!("client: vda grew to 1073741824 bytes");
    // The volume plugin grows `models`, the disk's last partition, to the
    // new end, and moves the backup GPT there: all of the disk but the
    // backup's 33 blocks.
    let models = Key::new("storage", "storage.Partition.v1.state", "vda4");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let now = check("reading models", writer.get(&models));
        let filled = now.as_ref().is_some_and(|models| {
            let number = |name: &str| {
                line(models, name)
                    .split_once('=')
                    .and_then(|(_, value)| value.parse::<u64>().ok())
            };
            line(models, "partlabel") == "partlabel=models"
                && matches!(
                    (number("start"), number("size")),
                    (Some(start), Some(size)) if start + size == (1 << 30) - 33 * 512
                )
        });
        if filled {
            break;
        }
        if Instant::now() >= deadline {
            fail(
                "waiting for models to grow",
                format!("{models} never reached the disk's end: {now:?}"),
            );
        }
        thread::sleep(Duration::from_millis(10));
    }
    println!("client: models grew to fill the disk");
    wait_for_lines(
        &mut writer,
        &hostname,
        &[
            ("hostname", "node-1073741824"),
            (
                "source",
                "network/network.Hostname.v1.configuration/default",
            ),
        ],
        slow,
    );
    println!(
        "client: the hostname followed the disk to {}",
        kernel_hostname()
    );
    wait_for_value_within(&mut writer, &eth0, "carrier", "1", slow);
    println!("client: eth0 got its carrier back");

    // Every observed record's cause, as this reader may see it, can be
    // followed, and following causes always ends: at the config that
    // controls it, at the kernel, or where the store hides the next from
    // this reader; never at a record that isn't there, and never in a loop.
    let mut everything = check("watching the store", connect().watch_all());
    let Event::Snapshot(records) = check("watching the store", everything.next_event()) else {
        fail("watching the store", "it began with no snapshot");
    };
    let by_key: std::collections::BTreeMap<String, &store::Record> =
        records.iter().map(|r| (r.key.to_string(), r)).collect();
    // Every declared observation must have a sound source chain, even
    // when it cannot serve as an expression input. Keep checking the
    // original state records too if discovery missed a declaration.
    let declared: std::collections::BTreeSet<_> = store::telemetry::select(&records, |_| true)
        .map(|r| &r.key)
        .collect();
    let follows = |r: &store::Record| declared.contains(&r.key) || r.key.r#type.ends_with(".state");
    let observed: Vec<&store::Record> = records.iter().filter(|r| follows(r)).collect();
    for record in &observed {
        let mut at = *record;
        let mut steps = 0;
        loop {
            let source = store::Read::of(&at.spec).source().map(str::to_owned);
            // No source line: the store hides one this reader couldn't
            // follow, so the chain ends there. One that names a record
            // the reader can't find is broken.
            let Some(source) = source else {
                break;
            };
            if source == "kernel" {
                break;
            }
            let Some(next) = by_key.get(&source) else {
                fail(
                    "following the sources",
                    format!("{} comes from {source}, which isn't there", at.key),
                );
            };
            if !follows(next) {
                break;
            }
            steps += 1;
            if steps > 8 {
                fail(
                    "following the sources",
                    format!("{} goes round in a loop", record.key),
                );
            }
            at = next;
        }
    }
    println!(
        "client: every observed record traces to config or the kernel ({} of them)",
        observed.len()
    );

    // The root is read-only: writes go under /run/node.
    match std::fs::write("/etc/test", b"") {
        Err(err) if err.raw_os_error() == Some(30) => {
            println!("client: writing to /etc was refused: read-only file system");
        }
        other => fail("writing to /etc", format!("got {other:?}")),
    }
    // No program writes into the kernel's log: only root may, and init alone
    // runs as root. A line there would carry the user facility anyway, which
    // the kernel's faults never do.
    match std::fs::OpenOptions::new().write(true).open("/dev/kmsg") {
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            println!("client: writing to /dev/kmsg was refused: permission denied");
        }
        other => fail("writing to /dev/kmsg", format!("got {other:?}")),
    }
    // Each program has a mount namespace of its own, where /run is
    // read-only but for its own paths: the client has none, so it can't
    // write where the servers put their sockets, or the network its files.
    for path in ["/run/node/run/other", "/run/node/etc/client"] {
        match std::fs::write(path, b"") {
            Err(err) if err.raw_os_error() == Some(30) => {}
            other => fail(
                "writing another program's path",
                format!("{path}: {other:?}"),
            ),
        }
    }
    println!(
        "client: writing another program's paths in /run was refused: read-only in its own namespace"
    );
    // Landlock stands behind the namespace: a path the namespace leaves
    // writable, and its owner may write, Landlock doesn't let it.
    match std::fs::write("/run/node/unguarded/client/landlock", b"") {
        Err(err) if err.raw_os_error() == Some(13) => {
            println!("client: Landlock refused a write the namespace allowed");
            // Nor may it try a recovery phrase: only the console may, so
            // no program can spend the TPM's allowance of wrong guesses.
            match writer.recover("0000-0000-0000-0000-0000-0000-0000-0000") {
                Err(err) if err.to_string().contains("only the console") => {
                    println!("client: trying a recovery phrase was refused: only the console may");
                }
                other => fail("trying a recovery phrase", format!("got {other:?}")),
            }
            // It declares r and w, no x, so asking for a reboot, which
            // needs x:node.Reboot, is refused, though it's a program on the
            // node; and to it, an intent it can't run isn't there.
            match writer.reboot() {
                Err(err)
                    if err
                        .to_string()
                        .contains("node has no kind Reboot version v1") =>
                {
                    println!(
                        "client: asking for a reboot was refused: it declares no x:node.Reboot"
                    );
                }
                other => fail("asking for a reboot", format!("got {other:?}")),
            }
            // UEFI's variables, through trust: anyone may read one, and
            // only the boot plugin write, and only its boot entries.
            const GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";
            match Client::connect(store::TRUST_SOCKET) {
                Ok(mut trust) => {
                    match trust.get_variable("SecureBoot", GLOBAL) {
                        Ok(Some((_, data))) if data.len() == 1 => println!(
                            "client: reading SecureBoot through trust was allowed: {}",
                            if data == [1] { "on" } else { "off" }
                        ),
                        other => fail("reading SecureBoot through trust", format!("got {other:?}")),
                    }
                    match trust.set_variable("BootNext", GLOBAL, 7, &[0, 0]) {
                        Err(err)
                            if err.to_string().contains("PermissionDenied")
                                || err.to_string().contains("may not") =>
                        {
                            println!("client: setting a UEFI variable through trust was refused");
                        }
                        other => fail(
                            "setting a UEFI variable through trust",
                            format!("got {other:?}"),
                        ),
                    }
                }
                Err(err) => fail("reaching trust", err.to_string()),
            }
            // A writer is its opener's: naming another program's, whose
            // IDs are small numbers handed out in turn, is refused.
            let mut forger = check("connecting to forge", Client::connect(store::SOCKET));
            let mut theirs = 0;
            for id in 1..=64 {
                forger.name_writer(id);
                let key = Key::new("network", "network.Link.v1.state", "forged");
                match forger.create(key, store::Written::sent(b"up: true\n".to_vec())) {
                    Ok(_) => fail("forging a writer", format!("writer {id} wrote")),
                    Err(err) if err.to_string().contains("another program's") => theirs += 1,
                    Err(_) => {}
                }
            }
            if theirs == 0 {
                fail("forging a writer", "no other program's writer was named");
            }
            println!("client: writing as another program's writer was refused");
        }
        other => fail("writing past Landlock", format!("got {other:?}")),
    }
    // IMA runs only the signed image's programs: a copy of this one,
    // written to memory, is refused.
    let copy = check(
        "copying the client to memory",
        std::fs::read("/proc/self/exe").and_then(|bytes| {
            let mut file = syscall::process::memfd(c"client")?;
            std::io::Write::write_all(&mut file, &bytes)?;
            Ok(file)
        }),
    );
    let path = format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(&copy));
    match std::process::Command::new(&path)
        .env("CLIENT_FROM_MEMORY", "1")
        .status()
    {
        Err(err) if err.raw_os_error() == Some(13) => {
            println!("client: IMA refused to run a program from memory");
        }
        other => fail("running a program from memory", format!("got {other:?}")),
    }

    // Said before the note that says so, which the holdout waits for
    // before it asks init to shut down, so the line is out first.
    println!("client: done");
    check(
        "writing the done note",
        writer.create(
            Key::new("fixture", "fixture.Note.v1", "done"),
            store::Written::sent(Vec::new()),
        ),
    );
    loop {
        thread::sleep(Duration::from_secs(60));
    }
}

/// Has `client` sign its applies as the test signer the image carries,
/// since the test node takes only signed config.
fn sign(client: &mut Client) {
    let signer = check("reading the test signer", std::fs::read(SIGNER));
    let signer = pki::Credentials::decode(&signer)
        .unwrap_or_else(|| fail("reading the test signer", "it's malformed"));
    check("signing as the test signer", client.sign_as(&signer));
}

/// The test signer's credentials, which xtask packs into test images.
const SIGNER: &str = "/etc/node/signer";

/// Connects to stored, waiting for it to start listening.
fn connect() -> Client {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match Client::connect(SOCKET) {
            Ok(mut client) => {
                sign(&mut client);
                return client;
            }
            Err(err) if Instant::now() >= deadline => fail("connecting", err),
            Err(_) => thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// The network settings the source program applies, and the pieces the
/// client builds its own from.
const LO: &str = "\
api:
  namespace: network
  kind: Link
  version: v1
  facet: configuration
spec:
  name: lo
  up: true
";
const ETH0: &str = "\
api:
  namespace: network
  kind: Link
  version: v1
  facet: configuration
spec:
  name: eth0
";
const SOURCE_SETTINGS: &str = "\
api:
  namespace: network
  kind: Link
  version: v1
  facet: configuration
spec:
  name: lo
  up: true
---
api:
  namespace: network
  kind: Link
  version: v1
  facet: configuration
spec:
  name: eth0
  up: true
  dhcp: true
";
const ADDRESS: &str = "\
api:
  namespace: network
  kind: Address
  version: v1
  facet: configuration
spec:
  name: lan
  link: eth0
  address: 10.0.2.99/24
";
/// The default route, set by hand.
const DEFAULT_ROUTE: &str = "\
api:
  namespace: network
  kind: Route
  version: v1
  facet: configuration
spec:
  name: default
  to: default
  via: 10.0.2.2
";
const ROUTE: &str = "\
api:
  namespace: network
  kind: Route
  version: v1
  facet: configuration
spec:
  name: documentation
  to: 198.51.100.0/24
  via: 10.0.2.2
";
const TIME_SYNC: &str = "\
api:
  namespace: time
  kind: Sync
  version: v1
  facet: configuration
spec:
  servers:
    - 127.0.0.123
";
/// A hostname read from the disk's size, which grows during the run.
const HOSTNAME_FROM_DISK: &str = "\
api:
  namespace: network
  kind: Hostname
  version: v1
  facet: configuration
spec:
  hostname: node-${storage.Disk.v1.state/vda#size}
";
const HOSTNAME: &str = "\
api:
  namespace: network
  kind: Hostname
  version: v1
  facet: configuration
spec:
  hostname: node1
";
const RESOLVER: &str = "\
api:
  namespace: network
  kind: Resolver
  version: v1
  facet: configuration
spec:
  nameservers:
    - 127.0.0.54
  search:
    - test
";

/// Waits until the condition `name` of `namespace` has `status`, and
/// returns it.
fn wait_for_condition(
    store: &mut Client,
    namespace: &str,
    name: &str,
    status: bool,
    timeout: Duration,
) -> store::Condition {
    let deadline = Instant::now() + timeout;
    loop {
        let found = check("reading the conditions", store.conditions(Some(namespace)))
            .into_iter()
            .find(|condition| condition.name == name);
        match found {
            Some(condition) if condition.status == status => return condition,
            other if Instant::now() >= deadline => fail(
                "waiting for a condition",
                format!("{namespace}/{name} never became {status}: {other:?}"),
            ),
            _ => thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// The value `name` holds in the spec of `record`, an expanded document as
/// the store keeps it: the whole document, its fields under `spec`.
fn expanded_value(record: &[u8], name: &str) -> Option<String> {
    let mut documents = config::yaml::parse(&String::from_utf8_lossy(record)).ok()?;
    let (_, document) = documents.pop()?;
    document.get("spec")?.get(name)?.as_str().map(str::to_owned)
}

/// The hostname the kernel holds now.
fn kernel_hostname() -> String {
    let name = check(
        "reading the hostname",
        std::fs::read_to_string("/proc/sys/kernel/hostname"),
    );
    name.trim_end().to_owned()
}

/// Applies `settings`, the whole set for their namespace, which replaces
/// what's active, the way an editor would: what they leave out is deleted
/// (`config::replacing`), based on the config as read.
/// If the config changed between the read and the apply, as an editor
/// would, it reads it again and applies again, up to three times, saying
/// each time.
fn apply_settings(store: &mut Client, settings: &str) {
    for attempt in 1..=3 {
        let current = check("reading the config", store.config(None));
        let whole = match config::replacing(&current, settings) {
            Ok(whole) => whole,
            Err(why) => fail("applying settings", why),
        };
        match check(
            "applying settings",
            store.apply_with_parent(&whole, None, &current),
        ) {
            (true, _) => return,
            (false, verdicts)
                if attempt < 3
                    && verdicts.iter().any(|verdict| {
                        verdict.rejection.as_deref().is_some_and(|why| {
                            why.starts_with("this apply was made against an older config")
                        })
                    }) =>
            {
                println!(
                    "client: the config changed after it was read (attempt {attempt}); reading it again"
                );
            }
            (false, verdicts) => fail("applying settings", format!("{verdicts:?}")),
        }
    }
}

/// The record at `key` as it stands now.
fn current(store: &mut Client, key: &Key) -> store::Record {
    match check("reading", store.get(key)) {
        Some(record) => record,
        None => fail("reading", format!("{key} is missing")),
    }
}

/// Waits until the record at `key` exists and its spec has the line
/// `<name>=<value>`, and returns it.
fn wait_for_value(store: &mut Client, key: &Key, name: &str, value: &str) -> store::Record {
    wait_for_value_within(store, key, name, value, TIMEOUT)
}

/// Like `wait_for_value`, but waiting up to `timeout`.
fn wait_for_value_within(
    store: &mut Client,
    key: &Key,
    name: &str,
    value: &str,
    timeout: Duration,
) -> store::Record {
    let want = format!("{name}={value}");
    let deadline = Instant::now() + timeout;
    loop {
        let now = check("reading", store.get(key));
        if let Some(record) = now.as_ref().filter(|r| line(r, name) == want) {
            return record.clone();
        }
        if Instant::now() >= deadline {
            fail("waiting", format!("{key} never had {want}: {now:?}"));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// The `<name>=<value>` line of a record's spec, or nothing.
/// Whether `spec`, a record as the store keeps it, is what `wanted` says:
/// each field `wanted` gives, with its value, whatever else it holds and in
/// whatever order; or, for a record of bytes that aren't fields, those
/// bytes.
fn same(spec: &[u8], wanted: &[u8]) -> bool {
    let fields = store::Read::of(wanted).fields();
    if fields.is_empty() {
        return spec == wanted;
    }
    let pairs: Vec<(&str, &str)> = fields
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    holds(spec, &pairs)
}

/// Whether `spec`, a record as the store keeps it, YAML, gives each
/// field its wanted value (one of a list's items, for a list).
fn holds(spec: &[u8], wanted: &[(&str, &str)]) -> bool {
    store::Read::of(spec).holds(wanted)
}

fn line(record: &store::Record, name: &str) -> String {
    store::Read::of(&record.spec)
        .get(name)
        .map(|value| format!("{name}={value}"))
        .unwrap_or_default()
}

/// Waits until the record at `key` holds `spec`, or is gone for `None`.
fn wait_for(store: &mut Client, key: &Key, spec: Option<&[u8]>) {
    wait_for_within(store, key, spec, TIMEOUT);
}

/// Like `wait_for`, but waiting up to `timeout`.
fn wait_for_within(store: &mut Client, key: &Key, spec: Option<&[u8]>, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        let now = check("reading", store.get(key));
        let arrived = match (now.as_ref(), spec) {
            (None, None) => true,
            (Some(record), Some(wanted)) => same(&record.spec, wanted),
            _ => false,
        };
        if arrived {
            return;
        }
        if Instant::now() >= deadline {
            fail(
                "waiting for the mirror",
                format!("{key} is {now:?}, not {spec:?}"),
            );
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Waits up to `timeout` for the record at `key` to hold every one of
/// `lines`, whatever else it holds: a record gains fields as its owner
/// says more, and a check names only what it checks.
fn wait_for_lines(store: &mut Client, key: &Key, lines: &[(&str, &str)], timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        let now = check("reading", store.get(key));
        if now
            .as_ref()
            .is_some_and(|record| holds(&record.spec, lines))
        {
            return;
        }
        if Instant::now() >= deadline {
            fail(
                "waiting for the record",
                format!(
                    "{key} is {:?}, without all of {lines:?}",
                    now.as_ref()
                        .map(|record| String::from_utf8_lossy(&record.spec))
                ),
            );
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn check<T, E: Display>(step: &str, result: Result<T, E>) -> T {
    result.unwrap_or_else(|err| fail(step, err))
}

fn fail(step: &str, why: impl Display) -> ! {
    println!("client: {step} failed: {why}");
    process::exit(1)
}
