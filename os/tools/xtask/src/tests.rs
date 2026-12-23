// SPDX-License-Identifier: MPL-2.0

//! Check the builder and the observations that decide whether a boot
//! succeeded.

#[test]
fn the_cuda_target_uses_the_driver_that_the_board_ships() {
    use super::image::cuda_variant;
    for (name, driver) in [("spark", "nvidia"), ("jetson", "nvgpu")] {
        let variant = cuda_variant(name).unwrap();
        assert_eq!(variant.label, driver);
        assert_eq!(variant.args, &[format!("DRIVER={driver}")]);
    }
    for name in ["", "../boards/spark", "qemu", "absent"] {
        assert!(cuda_variant(name).is_err());
    }
}

#[test]
fn a_board_disk_covers_the_backup_table_in_whole_mib() {
    for name in ["spark", "jetson"] {
        let (_, spec) = super::image::board(name).unwrap();
        let size = super::image::disk_size(&spec).unwrap();
        let minimum = spec.layout.least().max(3 << 30);
        assert!(size.is_multiple_of(1 << 20));
        assert!(size >= minimum && size - minimum < 1 << 20);
    }
}

#[test]
fn the_image_builder_owns_program_declarations_and_inventories() {
    for path in [
        plugin::inventory::BASE,
        plugin::inventory::ADDITIONS,
        "/etc/plugins",
        "/etc/plugins/meter.yaml",
        "/etc/./plugins/meter.yaml",
        "/etc/node/../plugins/meter.yaml",
    ] {
        assert!(super::image::payload_path(path).is_err(), "{path}");
    }
    assert_eq!(
        super::image::payload_path("/bin/meter").unwrap(),
        "bin/meter"
    );
}

#[test]
fn the_kernel_command_line_namespaces_node_options_only() {
    use super::image::Image;
    let (_, board) = super::image::board("qemu").unwrap();
    let prefix = env!("CLI");
    for image in [
        Image::Boot,
        Image::Board("qemu"),
        Image::Run,
        Image::Reboot,
        Image::Upgrade,
        Image::Broken,
    ] {
        let line = image.cmdline(&board);
        let words = line.split_whitespace().collect::<Vec<_>>();
        assert!(words.contains(&"console=ttyAMA0"), "{line}");
        for option in [
            "panic=-1",
            "slab_nomerge",
            "page_alloc.shuffle=1",
            "hash_pointers=always",
        ] {
            assert!(words.contains(&option), "{line}");
        }
        let mut expected = vec![format!("{prefix}.node.watchdog=30")];
        if !matches!(image, Image::Boot | Image::Board(_)) {
            expected.push(format!("{prefix}.node.console=plain"));
        }
        assert_eq!(
            words
                .iter()
                .copied()
                .filter(|arg| arg.contains("node."))
                .collect::<Vec<_>>(),
            expected,
            "{line}"
        );
    }
}

#[test]
fn the_mirror_token_is_read_from_the_fixture() {
    // The check's plain text is the fixture's own, found, never empty.
    assert!(!super::scenarios::mirror_token().is_empty());
}

use super::scenarios::check;

/// The sweep of what a node publishes fails on the first thing with no
/// description, by name, and on nothing read.
#[test]
fn the_sweep_names_what_says_nothing() {
    let record = |namespace: &str, r#type: &str, spec: &str| store::Record {
        key: store::Key::new(namespace, r#type, "default"),
        version: 1,
        spec: spec.as_bytes().to_vec(),
        phase: store::Phase::Active,
        finalizers: Vec::new(),
    };
    let condition = |namespace: &str, name: &str| store::Condition {
        namespace: namespace.to_owned(),
        name: name.to_owned(),
        status: true,
        reason: String::new(),
        since: String::new(),
        source: Vec::new(),
    };
    let good = vec![
        record(
            "lab",
            "lab.Link.v1.state.schema",
            "class: state\ndescription: a link\nfields:\n  - name: up\n    type: text\n    description: whether it's up\n",
        ),
        record(
            "lab",
            "lab.schema",
            "class: namespace\ndescription: a lab\nconditions:\n  - name: ready\n    description: whether it's ready\n",
        ),
    ];
    let said = [condition("lab", "ready")];
    assert_eq!(super::scenarios::undescribed(&good, &said), Ok((1, 1, 1)));
    // A namespace holding a record with no schema of its own, and a
    // program that says nothing of what it is.
    let mut stray = good.clone();
    stray.push(record("carrier", "carrier.Hop.v1.state", ""));
    assert!(
        super::scenarios::undescribed(&stray, &said)
            .unwrap_err()
            .contains("carrier, which holds")
    );
    let mut program = good.clone();
    program.push(record(
        "node",
        "node.schema",
        "class: namespace\ndescription: the node\n",
    ));
    program.push(store::Record {
        key: store::Key::of("node.Program.v1.state", "api"),
        ..record("node", "x", "program: /bin/api\n")
    });
    assert!(
        super::scenarios::undescribed(&program, &said)
            .unwrap_err()
            .contains("says nothing of what the program is")
    );
    let mut bare = good.clone();
    bare[0] = record(
        "lab",
        "lab.Link.v1.state.schema",
        "class: state\ndescription: a link\nfields:\n  - name: up\n    type: text\n",
    );
    assert!(
        super::scenarios::undescribed(&bare, &said)
            .unwrap_err()
            .contains("lab.Link.v1.state.schema says nothing of itself")
    );
    let unsaid = [condition("lab", "ready"), condition("other", "up")];
    assert!(
        super::scenarios::undescribed(&good, &unsaid)
            .unwrap_err()
            .contains("other/up: no schema of other describes it")
    );
    // The store's own, where nothing is described yet: not a fault.
    let unmet = |namespace: &str, name: &str| store::Condition {
        status: false,
        ..condition(namespace, name)
    };
    let waiting = [condition("lab", "ready"), unmet("waiting", "satisfied")];
    assert_eq!(
        super::scenarios::undescribed(&good, &waiting),
        Ok((1, 1, 2))
    );
    // Satisfied and undescribed: its program runs and claimed nothing.
    let running = [condition("lab", "ready"), condition("waiting", "satisfied")];
    assert!(
        super::scenarios::undescribed(&good, &running)
            .unwrap_err()
            .contains("its program runs and has claimed nothing")
    );
    // described set there: a claim was refused.
    let refused = [condition("lab", "ready"), unmet("waiting", "described")];
    assert!(
        super::scenarios::undescribed(&good, &refused)
            .unwrap_err()
            .contains("a claim was refused")
    );
    assert!(
        super::scenarios::undescribed(&good, &[])
            .unwrap_err()
            .contains("none of a kind")
    );
    // Zero schemas checked fails, even when a namespace is described.
    for records in [&[][..], &good[1..]] {
        assert!(
            super::scenarios::undescribed(records, &[])
                .unwrap_err()
                .contains("none of a kind")
        );
    }
    assert!(
        super::scenarios::undescribed(&[], &said)
            .unwrap_err()
            .contains("none of a kind")
    );
    // Config kinds (including permanent and grants) and series schemas
    // are swept through the word gate too, and bad words fail.
    let mut with_kind = good.clone();
    with_kind.push(record(
        "lab",
        "lab.Duty.v1.schema",
        "class: intent\npermanent: yes\ndescription: a duty\ntype: map\nfields:\n  - name: intents\n    type: list\n    items:\n      type: text\n    grants: x\n    required: true\n    description: intents\n",
    ));
    assert_eq!(
        super::scenarios::undescribed(&with_kind, &said),
        Ok((2, 1, 1))
    );
    assert_eq!(
        super::scenarios::series_schema_keys(&with_kind),
        vec![store::Key::only("lab.Link.v1.state.series.schema")]
    );
    let mut bad_word = good.clone();
    bad_word[0] = record(
        "lab",
        "lab.Link.v1.state.schema",
        "class: state\ndescription: a link\nfields:\n  - name: up\n    type: text\n    shwon: yes\n    description: whether it's up\n",
    );
    assert!(
        super::scenarios::undescribed(&bad_word, &said)
            .unwrap_err()
            .contains("shwon isn't a schema word")
    );
    let mut bad_value = good.clone();
    bad_value[0] = record(
        "lab",
        "lab.Link.v1.state.schema",
        "class: state\npersist: no\ndescription: a link\nfields:\n  - name: up\n    type: text\n    description: whether it's up\n",
    );
    assert!(
        super::scenarios::undescribed(&bad_value, &said)
            .unwrap_err()
            .contains("persist: no isn't yes")
    );
    // Every config kind on a booted node has a schema, and every field
    // of it is described at any depth.
    let mut with_kind = good.clone();
    with_kind.push(record(
        "lab",
        "lab.Setting.v1.schema",
        "class: intent\ndescription: a setting\ntype: map\nfields:\n  - name: routes\n    type: list\n    description: its routes\n    items:\n      type: map\n      fields:\n        - name: via\n          type: text\n          description: next hop\n",
    ));
    with_kind.push(store::Record {
        key: store::Key::of("lab.Setting.v1", "a"),
        ..record("lab", "lab.Setting.v1", "routes:\n")
    });
    assert_eq!(
        super::scenarios::undescribed(&with_kind, &said),
        Ok((2, 1, 1))
    );
    // A config kind with its description removed bites.
    let mut undescribed_kind = good.clone();
    undescribed_kind.push(record(
        "lab",
        "lab.Setting.v1.schema",
        "class: intent\ntype: map\nfields:\n  - name: name\n    type: text\n    description: its name\n",
    ));
    assert!(
        super::scenarios::undescribed(&undescribed_kind, &said)
            .unwrap_err()
            .contains("lab.Setting.v1.schema says nothing of itself: the type has no description")
    );
    // A config kind with an undescribed field at depth bites.
    let mut undescribed_depth = good.clone();
    undescribed_depth.push(record(
        "lab",
        "lab.Setting.v1.schema",
        "class: intent\ndescription: a setting\ntype: map\nfields:\n  - name: routes\n    type: list\n    description: its routes\n    items:\n      type: map\n      fields:\n        - name: via\n          type: text\n",
    ));
    assert!(
        super::scenarios::undescribed(&undescribed_depth, &said)
            .unwrap_err()
            .contains("routes.via has no description")
    );
    // A config kind record with no schema at all bites.
    let mut missing_schema = good.clone();
    missing_schema.push(store::Record {
        key: store::Key::of("lab.Setting.v1", "a"),
        ..record("lab", "lab.Setting.v1", "name: a\n")
    });
    assert!(
        super::scenarios::undescribed(&missing_schema, &said)
            .unwrap_err()
            .contains("lab.Setting.v1/a has no schema describing its type")
    );
}

/// Walk the tree independently of the image builder. Each declaration
/// must lead back to precisely the folder where it was written.
#[test]
fn every_program_resolves_to_its_one_folder() {
    fn declared(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() && path.file_name().is_some_and(|n| n != "target") {
                if path.join(plugin::FILE).is_file() {
                    out.push(path.clone());
                }
                declared(&path, out);
            }
        }
    }
    let mut checked = 0;
    let all = super::image::declarations(&super::wants::folders()).unwrap();
    for top in super::wants::folders() {
        let mut programs = Vec::new();
        declared(&top, &mut programs);
        for folder in programs {
            let text = std::fs::read_to_string(folder.join(plugin::FILE)).unwrap();
            let program = plugin::Declaration::parse("test", &text).unwrap();
            let index = super::image::program_index(&all, &program.path).unwrap();
            assert_eq!(all[index].folder, folder, "the program {}", program.path);
            checked += 1;
        }
    }
    assert_eq!(checked, all.len());
    assert!(checked > 0, "no program found under the layers");
}

#[test]
fn fixture_paths_resolve_once_and_in_the_requested_order() {
    let fixtures = super::image::fixtures(&super::image::TESTS).unwrap();
    let paths: Vec<_> = fixtures.iter().map(|p| p.path.as_str()).collect();
    assert_eq!(paths, super::image::TESTS);
    assert!(super::image::fixtures(&["/another/place/client"]).is_err());
    assert!(super::image::fixtures(&[super::image::CLIENT, super::image::CLIENT]).is_err());
    let mut duplicate = super::image::fixtures(&[super::image::CLIENT]).unwrap();
    duplicate.extend(super::image::fixtures(&[super::image::CLIENT]).unwrap());
    assert!(super::image::program_index(&duplicate, super::image::CLIENT).is_err());
}

/// What ships comes from the declarations alone. On every board, in
/// every image: each program declared under the node's own folders
/// ships in the base image exactly where its board carries what it
/// needs of one, each an extension carries exactly where the image
/// carries that extension, and every program packed has a declaration
/// with its path. Each board's set is printed.
#[test]
fn what_ships_comes_from_the_declarations() {
    use super::image::{Image, board, declarations, declared, discovered, packed};
    use super::root;
    let mut names: Vec<String> = ["src/machine/boards", "tests/fixtures/boards"]
        .iter()
        .flat_map(|dir| std::fs::read_dir(root().join(dir)).unwrap().flatten())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let all = declarations(
        &super::wants::DECLARED
            .iter()
            .copied()
            .chain(["tests/fixtures"])
            .map(|top| root().join(top))
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let base = discovered().unwrap();
    assert!(
        !base.is_empty(),
        "no program declared under the node's folders"
    );
    for name in names {
        let leaked: &'static str = Box::leak(name.clone().into_boxed_str());
        let images = [
            Image::Run,
            Image::Boot,
            Image::Reboot,
            Image::Upgrade,
            Image::Board(leaked),
        ];
        for image in images.into_iter().filter(|image| image.board() == name) {
            let (text, parsed) = board(&name).unwrap();
            let shipped = declared(image, &parsed).unwrap();
            // Check the actual files the builder will measure, including
            // the additional roles beside a program's main declaration.
            let files = super::image::program_files(image, &parsed).unwrap();
            let mut inventory = plugin::inventory::Manifest::default();
            for (program, path) in &files {
                let source = std::fs::read_to_string(path).unwrap();
                let declaration = plugin::Declaration::parse(program, &source).unwrap();
                declaration.check_roles().unwrap();
                inventory.record(program, source.as_bytes()).unwrap();
            }
            for (program, folder) in &shipped {
                assert!(files.contains(&(program.clone(), folder.join(plugin::FILE))));
                for entry in std::fs::read_dir(folder).unwrap() {
                    let entry = entry.unwrap();
                    let file = entry.file_name();
                    if let Some(role) = file.to_str().unwrap().strip_suffix(plugin::ROLE) {
                        assert!(files.contains(&(format!("{program}-{role}"), entry.path())));
                    }
                }
            }
            let has = |program: &str| shipped.iter().any(|(name, _)| name == program);
            for program in &base {
                assert_eq!(
                    has(&program.name),
                    program.declaration.unmet_on(&text).is_empty(),
                    "{} on {name}",
                    program.name
                );
            }
            let extensions = image.extensions(&parsed);
            for program in all.iter().filter(|p| p.declaration.extension.is_some()) {
                let carried_here = extensions
                    .iter()
                    .any(|e| program.declaration.extension.as_ref() == Some(e));
                assert_eq!(
                    has(&program.name),
                    carried_here,
                    "{} on {name}",
                    program.name
                );
            }
            let paths: Vec<String> = shipped
                .iter()
                .map(|(program, folder)| {
                    let text = std::fs::read_to_string(folder.join(plugin::FILE))
                        .unwrap_or_else(|_| panic!("{program} ships without a declaration"));
                    plugin::Declaration::parse(program, &text).unwrap().path
                })
                .collect();
            let (_, files) = packed(image, &text).unwrap();
            for file in &files {
                assert!(
                    paths.contains(file),
                    "{file} is packed on {name} without a declaration"
                );
            }
            if matches!(image, Image::Board(_)) {
                let mut set: Vec<&str> = shipped.iter().map(|(n, _)| n.as_str()).collect();
                set.sort_unstable();
                println!("ships on {name}: {}", set.join(" "));
            }
        }
    }
}

/// A program on a board that doesn't carry what it needs of one is
/// refused, in words naming the program and the line.
#[test]
fn a_program_its_board_doesnt_carry_is_refused() {
    let tee = plugin::Declaration::parse(
        "tee",
        "description: a program for the test\npath: /bin/plugins/tee\nuser: 1500\nboard:\n  tee: ree\n",
    )
    .unwrap();
    assert_eq!(
        super::image::on_its_board(&tee, "cmdline: console=ttyAMA0\n")
            .unwrap_err()
            .to_string(),
        "tee needs board tee: ree, which this board does not carry"
    );
    assert!(super::image::on_its_board(&tee, "# OP-TEE through Linux\ntee: ree\n").is_ok());
}

/// init's kernel list reads, every item a requirement, and nothing
/// else is a key it has.
#[test]
fn inits_kernel_list_reads() {
    let path = super::root().join("src/boot/init/kernel");
    let asked = super::kernel::init_kernel(&path).unwrap();
    assert_eq!(asked.len(), 25);
    let other = std::env::temp_dir().join(format!("init-kernel-{}", std::process::id()));
    std::fs::write(&other, "kernel:\n  - CONFIG_IMA=y\nwhy: no\n").unwrap();
    assert!(super::kernel::init_kernel(&other).is_err());
    std::fs::write(&other, "CONFIG_IMA=y\n").unwrap();
    assert!(super::kernel::init_kernel(&other).is_err());
    let _ = std::fs::remove_file(&other);
}

/// The console of a good boot, trimmed to the lines `check` looks at.
const GOOD: &str = "\
proc /proc proc rw,nosuid,nodev,noexec,relatime 0 0
sysfs /sys sysfs rw,nosuid,nodev,noexec,relatime 0 0
none /dev devtmpfs rw,nosuid,noexec,relatime 0 0
tmpfs /run tmpfs rw,nosuid,nodev,noexec,relatime,mode=755 0 0
init: / is read-only
init: started /bin/state as 90
init: started /bin/orphans as 27
init: started /bin/client as 91
init: started /bin/holdout as 28
state: serving the store on /run/node/run/state/store.sock
orphans: started 29 30 31, exiting
client: created fixture.Note.v1/first at version 1
client: watch began with fixture.Note.v1/first
client: updated fixture.Note.v1/first to version 2
client: watch saw version 2
client: update from version 1 refused: fixture.Note.v1/first has changed: it is at version 2
client: mirror wrote HELLO
client: mirror wrote GOODBYE
client: input is deleting, held by mirror
client: input deleted after mirror removed its output
client: writing mirror's output refused: fixture.Output.v1/greeting is not this writer's to write: its type is unclaimed
client: claiming mirror's output refused: user 1105 may not claim fixture.Output.v1: no declaration of that user names it (type=)
client: storage published vda, size=805306368
client: vda is /dev/vda, by-id virtio-test-disk, with a by-path name
client: /dev/disk/by-id/virtio-test-disk leads to /dev/vda
client: vda is a GPT: vda1 is boot, FAT labeled BOOT; vda2 is state, encrypted with LUKS2 and open as a volume; both linked under /dev/disk
client: the fixture extension is mounted at /extensions/fixture from extensions-a through dm-verity; it reads back, and writing there is refused
client: slot A is committed and booted, with Boot0002; this boot came from the fallback, its copy
client: network published eth0, mac=52:54:00:12:34:56
client: network published lo
client: eth0 is up
client: eth0 leased 10.0.2.15/24, router=10.0.2.2
client: network published eth0:10.0.2.15/24 and lo:127.0.0.1/8
client: eth0:10.0.2.15/24 traces to its lease, and the lease to network.Link.v1.configuration/eth0
client: the network's rule reachable holds
client: network published the Link schema, mtu 68 to 4294967295
client: config rejected: spec.up: `maybe` is not true or false
client: applied an MTU, an address and a route through config
client: eth0's MTU is 1400, from config
client: eth0:10.0.2.99/24 is on the link, from its own document
client: 198.51.100.0/24 goes through 10.0.2.2 on eth0, the link the kernel picked
client: the config reads back as network.Address.v1.configuration/lan, network.Link.v1.configuration/eth0, network.Link.v1.configuration/lo, network.Route.v1.configuration/documentation
client: the address and the route were taken back out
client: network published default:10.0.2.2 and 10.0.2.0/24:eth0
client: the default route reaches 192.0.2.1 from 10.0.2.15
client: resolv.conf has the lease's name server, 10.0.2.3
client: config rejected: network requires reachable: a link the node has, up and not lo, with DHCP, or an Address and a Route to default through it
client: the ended lease's address, route and name server were taken back out
client: a new lease brought them back
client: the hostname is node0, from the lease
client: the hostname is node1, from config
client: the hostname is node0 again without config
client: node0 and node0.lan.test resolve to 10.0.2.15 through /etc/hosts
client: resolved node.test to 10.1.2.3 through the resolver
client: resolved node to 10.1.2.3 through the search domain test
client: the clock stepped 30 s forward to 127.0.0.123's time and is synchronized
client: a reference to nothing yet waits: network.Hostname.v1.configuration: spec.hostname: storage.Disk.v1.state/vdz is not there
client: the hostname is node-805306368, from the disk, and the config keeps the expression
client: a restarted program's state came back: orphans' is its start 4's
client: init's programs are published: network is running, orphans settled after restarts
client: the systems are published by layer: storage, with devices and volumes, in machine; trust in security
client: process 31 is /bin/plugins/network, a child of init, and kernel threads are left out
client: init alone runs as root: its 14 programs run as their own users
client: init started resident from the fixture extension, as the user its stamp declares
client: a new process appeared as /bin/orphans, child 100, and went once it ended
client: the node is ready: network/online, network/resolvable, node/running, time/synchronized
client: waiting for the host to change the machine
client: eth0 lost its carrier
client: the node is not ready: network/online: no link is up with a signal
client: vda grew to 1073741824 bytes
client: models grew to fill the disk
client: the hostname followed the disk to node-1073741824
client: eth0 got its carrier back
client: every observed record traces to config or the kernel (60 of them)
client: writing to /etc was refused: read-only file system
client: writing to /dev/kmsg was refused: permission denied
client: writing another program's paths in /run was refused: read-only in its own namespace
client: Landlock refused a write the namespace allowed
client: trying a recovery phrase was refused: only the console may
client: asking for a reboot was refused: it declares no x:node.Reboot
client: reading SecureBoot through trust was allowed: on
client: setting a UEFI variable through trust was refused
client: writing as another program's writer was refused
client: IMA refused to run a program from memory
client: done
init: reaped 27 (exit 0)
init: restarting /bin/orphans in 100 ms
init: started /bin/orphans as 32
orphans: started 33 34 35, exiting
init: reaped 32 (exit 0)
init: restarting /bin/orphans in 200 ms
init: reaped 29 (exit 0)
init: reaped 30 (exit 0)
init: reaped 31 (exit 0)
init: reaped 33 (exit 0)
init: reaped 34 (exit 0)
init: started /bin/orphans as 36
orphans: started 37 38 39, exiting
init: reaped 36 (exit 0)
init: restarting /bin/orphans in 400 ms
holdout: asking init to shut down
init: SIGTERM from 28, shutting down
init: sending SIGTERM to every process
init: reaped 35 (exit 0)
init: reaped 37 (signal SIGTERM)
init: reaped 38 (signal SIGTERM)
init: reaped 39 (signal SIGTERM)
init: reaped 90 (signal SIGTERM)
init: reaped 91 (signal SIGTERM)
init: sending SIGKILL to every process
init: reaped 28 (signal SIGKILL)
init: no children left
init: unmounted /run
init: unmounted /dev
init: unmounted /sys
init: unmounted /proc
[    2.324667] reboot: Power down";

fn console(text: &str) -> Vec<String> {
    text.lines().map(str::to_owned).collect()
}

#[test]
fn good_boot_passes() {
    assert_eq!(check(&console(GOOD)), Vec::<String>::new());
}

#[test]
fn kernel_message_after_a_pid_passes() {
    let text = GOOD.replace(
        "init: started /bin/holdout as 28",
        "init: started /bin/holdout as 28[    0.016644] clk: Disabling unused clocks",
    );
    assert_eq!(check(&console(&text)), Vec::<String>::new());
}

#[test]
fn stored_not_stopped_by_sigterm_fails() {
    let text = GOOD.replace(
        "init: reaped 90 (signal SIGTERM)",
        "init: reaped 90 (signal SIGKILL)",
    );
    assert_eq!(
        check(&console(&text)),
        ["/bin/state ending on SIGTERM at shutdown"]
    );
}

#[test]
fn kernel_message_after_a_client_step_passes() {
    let text = GOOD.replace(
        "client: watch saw version 2",
        "client: watch saw version 2[    0.016298] clocksource: Switched",
    );
    assert_eq!(check(&console(&text)), Vec::<String>::new());
}

#[test]
fn client_step_missing_fails() {
    let text = GOOD.replace("client: watch saw version 2\n", "");
    assert_eq!(
        check(&console(&text)),
        ["the client printing \"client: watch saw version 2\""]
    );
}

#[test]
fn unreaped_orphan_fails() {
    let text = GOOD.replace("init: reaped 30 (exit 0)\n", "");
    assert_eq!(check(&console(&text)), ["init reaping process 30"]);
}

#[test]
fn waits_that_do_not_grow_fail() {
    let text = GOOD.replace("in 200 ms", "in 100 ms");
    assert_eq!(
        check(&console(&text)),
        ["init restarting /bin/orphans after longer and longer waits"]
    );
}

#[test]
fn holdout_not_killed_fails() {
    let text = GOOD.replace(
        "init: reaped 28 (signal SIGKILL)",
        "init: reaped 28 (signal SIGTERM)",
    );
    assert_eq!(
        check(&console(&text)),
        ["init killing /bin/holdout after the grace period"]
    );
}

#[test]
fn missing_mount_and_unclean_shutdown_fail() {
    let text = GOOD
        .replace("none /dev devtmpfs rw,nosuid,noexec,relatime 0 0\n", "")
        .replace("[    2.324667] reboot: Power down", "");
    assert_eq!(
        check(&console(&text)),
        ["devtmpfs mounted on /dev", "the kernel powering off"]
    );
}

/// src/machine/kernel/config's departures: each option and command-line option
/// under its last section, excused only by a comment naming who asked.
#[test]
fn away_names_each_departure_with_its_source() {
    use plugin::kernel::Requirement;
    let config = "\
CONFIG_MODULES=y

# Away from what's asked.
# Each departure, and why.

# KSPP asks for no modules: the GPU drivers are signed modules.
CONFIG_MODULES=y

# Not yet, for KSPP: needs a test on each board.
# CONFIG_PAGE_TABLE_CHECK is not set
# CONFIG_WERROR is not set
# Unexplained.
# CONFIG_DEBUG_SG is not set
# not on the command line: hash_pointers=always
";
    let away = super::kernel::Away::read(config);
    let kspp = ["kspp".to_owned()];
    let line = |text: &str| Requirement::parse(text).unwrap();
    assert!(away.names(&line("# CONFIG_MODULES is not set")));
    // Asked as it is set: no departure.
    assert!(!away.names(&line("CONFIG_MODULES=y")));
    assert!(away.excuses(&line("# CONFIG_MODULES is not set"), &kspp, &[]));
    // Lines grouped under one comment share it.
    assert!(away.excuses(&line("CONFIG_WERROR=y"), &kspp, &[]));
    // A comment that doesn't name who asked excuses nothing.
    assert!(!away.excuses(&line("CONFIG_DEBUG_SG=y"), &kspp, &[]));
    assert!(!away.excuses(
        &line("CONFIG_PAGE_TABLE_CHECK=y"),
        &["init".to_owned()],
        &[]
    ));
    // Not named at all.
    assert!(!away.excuses(&line("CONFIG_DEBUG_WX=y"), &kspp, &[]));
    // The command line's own, under the comment above it.
    assert!(!away.excuses(&line("cmdline hash_pointers=always"), &kspp, &[]));
    // Before the section, nothing counts.
    assert!(
        super::kernel::Away::read("CONFIG_MODULES=y\n")
            .options
            .is_empty()
    );
}
