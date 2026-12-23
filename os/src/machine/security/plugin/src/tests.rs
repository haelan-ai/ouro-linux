// SPDX-License-Identifier: MPL-2.0

use super::*;

/// `text`, a declaration's `key=value` lines as these tests write them, as
/// a declaration is written: YAML, a list for each key that may repeat,
/// the board's lines a map.
fn declared(text: &str) -> String {
    use yaml::Value;
    let mut entries: Vec<(String, Value)> = Vec::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let Some((key, value)) = line.split_once('=') else {
            return text.to_owned();
        };
        let items: Vec<Value> = if key == "args" {
            value
                .split_whitespace()
                .map(|a| Value::Scalar(a.to_owned()))
                .collect()
        } else {
            vec![Value::Scalar(value.to_owned())]
        };
        let at = match entries.iter().position(|(k, _)| k == key) {
            Some(at) => at,
            None => {
                let empty = if key == BOARD {
                    Value::Map(Vec::new())
                } else if LISTS.contains(&key) {
                    Value::List(Vec::new())
                } else {
                    Value::Scalar(String::new())
                };
                entries.push((key.to_owned(), empty));
                entries.len() - 1
            }
        };
        match &mut entries[at].1 {
            Value::Map(lines) => {
                let (name, line) = value.split_once('=').unwrap_or((value, ""));
                lines.push((name.to_owned(), Value::Scalar(line.to_owned())));
            }
            Value::List(list) => list.extend(items),
            // Given twice: a second key, which YAML refuses, as it should.
            scalar if *scalar != Value::Scalar(String::new()) => {
                return format!("{}{key}: {value}\n", yaml::render(&Value::Map(entries)));
            }
            scalar => *scalar = Value::Scalar(value.to_owned()),
        }
    }
    yaml::render(&Value::Map(entries))
}

/// A declaration read from these tests' `key=value` lines.
fn parse(name: &str, text: &str) -> Result<Declaration, String> {
    Declaration::parse(name, &declared(text))
}

#[test]
fn a_declaration_reads_back_as_written() {
    let text = "description=a program for the test\npath=/bin/plugins/boot\nuser=1005\ngroup=disk\ncapability=SYS_ADMIN\ncapability=KILL\ntype=boot.Slot.v1.state\ntype=node.Program.v1.state\npermission=w:boot\nwritable=/run/node/run/boot\nmounts=own\ndelegate=yes\n";
    let declaration = parse("boot", text).unwrap();
    assert_eq!(declaration.user, 1005);
    assert_eq!(declaration.mounts, Mounts::Own);
    assert_eq!(declaration.encode(), declared(text));
    // Each type in its namespace: its name's first part, unless it says.
    assert_eq!(
        declaration.types,
        [
            ("boot".to_owned(), "boot.Slot.v1.state".to_owned()),
            ("node".to_owned(), "node.Program.v1.state".to_owned()),
        ]
    );
    assert_eq!(declaration.namespaces, ["boot", "node"]);
    assert!(parse("boot", &text.replace("type=node.", "type=init/node.")).is_err());
}

#[test]
fn a_nested_writer_lists_its_exact_namespace_and_round_trips() {
    let text = "description=a program for the test\npath=/bin/plugins/nested\nuser=1500\ntype=lab.tools.remote.Verdict.v1.state\ntype=lab.tools.remote.Link.v1.state\npermission=x:lab.tools.remote.Reset\nwait=lab.tools/ready\n";
    let declaration = parse("nested", text).unwrap();
    assert_eq!(declaration.namespaces, ["lab.tools.remote"]);
    assert_eq!(declaration.types[0].0, "lab.tools.remote");
    assert_eq!(declaration.encode(), declared(text));
    assert_eq!(
        Declaration::parse("nested", &declaration.encode())
            .unwrap()
            .types,
        declaration.types
    );
}

#[test]
fn a_prerequisite_is_a_role_of_one_declared_output() {
    let program = |fields: &str| {
        parse(
            "device",
            &format!("description=checks a device\npath=/bin/test\nuser=1500\n{fields}"),
        )
    };
    let d =
        program("prerequisite=lab.tools.Check.v1.condition\ntype=lab.tools.Prerequisite.v1.state")
            .unwrap();
    d.check_roles().unwrap();
    assert_eq!(d.prerequisites, ["lab.tools.Check.v1.condition"]);
    assert_eq!(d.types.len(), 2);
    assert_eq!(Declaration::parse("device", &d.encode()).unwrap(), d);
    for bad in [
        "prerequisite=lab.Check.v1.schema",
        "prerequisite=lab.Check",
        "prerequisite=lab/lab.Check.v1",
        "prerequisite=lab.Check.v1\ntype=lab.Check.v1",
        "prerequisite=lab.Check.v1\nprerequisite=lab.Check.v1",
    ] {
        assert!(program(bad).is_err(), "{bad}");
    }
    assert!(
        program("prerequisite=lab.Verdict.v1.state")
            .unwrap()
            .check_roles()
            .is_err()
    );
}

#[test]
fn dependency_decisions() {
    use std::fmt::Write as _;
    let mut rows = String::from("catalog\tgrant\tdependency\n");
    for (i, facet) in [".state", ".result", ".telemetry", ""].iter().enumerate() {
        let ty = format!("lab.remote.Check.v1{facet}");
        let producer = parse("producer", &format!("description=a producer\npath=/bin/test\nuser=1500\ntype={ty}\ntype=lab.remote.Other.v1")).unwrap();
        for (scope, permission, expected) in [
            ("space", "r:lab.remote", true),
            ("kind", "rw:lab.remote.Check", true),
            ("sibling", "rw:lab.remote.Other", false),
            ("parent", "r:lab", false),
            ("write", "w:lab.remote", false),
        ] {
            let reader = parse(
                "reader",
                &format!(
                    "description=a reader\npath=/bin/test\nuser=1501\npermission={permission}"
                ),
            )
            .unwrap();
            let (programs, _) = satisfied::programs(&[producer.clone(), reader]);
            let wants = &programs.iter().find(|p| p.name == "reader").unwrap().wants;
            let found = wants.contains(&ty);
            assert_eq!(found, expected);
            if scope == "kind" {
                assert_eq!(wants, std::slice::from_ref(&ty));
            }
            writeln!(rows, "{}\t{scope}\t{found}", i + 1).unwrap();
        }
    }
    if let Some(path) = std::env::var_os("DEPENDENCY_OUT") {
        std::fs::write(path, rows).unwrap();
    }
}

#[test]
fn a_judge_has_an_explicit_grant_and_reserves_its_output() {
    let program = |fields: &str| {
        parse(
            "judge",
            &format!("description=a nested judge\npath=/bin/test\nuser=1500\n{fields}"),
        )
    };
    let d = program("judge=lab.tools\njudge=other\ntype=lab.tools.Probe.v1.state").unwrap();
    d.check_roles().unwrap();
    assert_eq!(d.judges, ["lab.tools", "other"]);
    assert_eq!(d.namespaces, d.judges);
    assert_eq!(d.types[0].1, "lab.tools.Verdict.v1.state");
    assert_eq!(Declaration::parse("judge", &d.encode()).unwrap(), d);
    for bad in [
        "judge=lab.Tools",
        "judge=lab..tools",
        "judge=lab.*",
        "judge=lab\njudge=lab",
        "type=lab.Verdict.v1.state\njudge=lab",
    ] {
        assert!(program(bad).is_err(), "{bad}");
    }
    for raw in [
        "lab.Verdict.v1.state",
        "lab.Rule.v1.definition",
        "lab.Accepted.v1.effective",
        "lab.Proposal.v1.state",
        "lab.Expanded.v1.state",
        "lab.Rule.v1.condition",
        "config.Applied.v1.state",
    ] {
        let d = program(&format!("type={raw}")).unwrap();
        assert!(d.judges.is_empty());
        assert!(d.check_roles().is_err(), "{raw}");
    }
    let d = program("type=lab.Verdict.v1.other").unwrap();
    d.check_roles().unwrap();
    assert!(d.judges.is_empty());
}

#[test]
fn a_bad_declaration_says_why() {
    for (text, why) in [
        ("user=1000\n", "it names no path"),
        (
            "description=a program for the test\npath=/bin/x\n",
            "it names no user",
        ),
        (
            "description=a program for the test\npath=/bin/x\nuser=0\n",
            "no plugin runs as root",
        ),
        (
            "description=a program for the test\npath=/bin/x\nuser=1\ncapability=SYS_MODULE\n",
            "no plugin may have SYS_MODULE",
        ),
        (
            "description=a program for the test\npath=bin/x\nuser=1\n",
            "path=bin/x is not an absolute path",
        ),
        (
            "path=/bin/x\nuser=1\n",
            "it doesn't say what it is: give it a description= line",
        ),
        (
            "description=a program for the test\npath=/bin/x\nuser=1\nextension=cuda\n",
            "/bin/x is outside its extension, cuda",
        ),
        (
            "description=a program for the test\npath=/bin/x\nuser=1\nlaunch=yes\n",
            "launch is no key of a declaration",
        ),
        (
            "description=a program for the test\npath=/bin/x\nuser=1\nnamespace=x\n",
            "namespace=x: a declaration names each type it writes, type=<type>",
        ),
        (
            "description=a program for the test\npath=/bin/x\nuser=1\ntype=x.A.v1\ntype=x.A.v1\n",
            "type=x.A.v1 is named twice",
        ),
    ] {
        assert_eq!(parse("x", text).unwrap_err(), why, "{text}");
    }
}

#[test]
fn a_declaration_names_only_permissions_there_are() {
    let declared = parse(
        "p",
        "description=a program for the test\npath=/bin/p\nuser=1200\npermission=w:network\npermission=x:node.Reboot\n",
    )
    .unwrap();
    assert_eq!(declared.permissions, ["w:network", "x:node.Reboot"]);
    let refused = parse(
        "p",
        "description=a program for the test\npath=/bin/p\nuser=1200\npermission=models\n",
    )
    .unwrap_err();
    assert!(refused.contains("models is no permission"), "{refused}");
}

#[test]
fn a_fenced_and_limited_declaration_reads_back_as_written() {
    let text = "description=a program for the test\npath=/extensions/docs/bin/docs\nargs=--address 0.0.0.0:80 /extensions/docs/Docs\nuser=20000\ncapability=NET_BIND_SERVICE\nbind=tcp/80\nbind=udp/5353\nmemory=256MiB\ncpu=1\nextension=docs\n";
    let declaration = parse("docs", text).unwrap();
    assert_eq!(declaration.bind, [Port::Tcp(80), Port::Udp(5353)]);
    assert_eq!(declaration.memory, Some(256 << 20));
    assert_eq!(declaration.cpu, Some(CPU_PERIOD));
    assert_eq!(declaration.encode(), declared(text));
    for (cpu, quota) in [
        ("0.5", 50_000),
        ("0.25", 25_000),
        ("2", 200_000),
        ("0.01", 1000),
    ] {
        let text = format!("description=a program for the test\npath=/bin/x\nuser=1\ncpu={cpu}\n");
        let declaration = parse("x", &text).unwrap();
        assert_eq!(declaration.cpu, Some(quota), "{cpu}");
        assert_eq!(declaration.encode(), declared(&text));
    }
    for (memory, bytes) in [
        ("64KiB", 64 << 10),
        ("1GiB", 1 << 30),
        ("1536MiB", 1536 << 20),
    ] {
        let text =
            format!("description=a program for the test\npath=/bin/x\nuser=1\nmemory={memory}\n");
        let declaration = parse("x", &text).unwrap();
        assert_eq!(declaration.memory, Some(bytes), "{memory}");
        assert_eq!(declaration.encode(), declared(&text));
    }
    // Without them, nothing is fenced or limited.
    let plain = parse(
        "x",
        "description=a program for the test\npath=/bin/x\nuser=1\n",
    )
    .unwrap();
    assert!(plain.bind.is_empty() && plain.memory.is_none() && plain.cpu.is_none());
}

#[test]
fn a_bad_fence_or_limit_says_why() {
    for (line, why) in [
        ("bind=80", "bind=80 isn't tcp/<port> or udp/<port>"),
        (
            "bind=sctp/80",
            "bind=sctp/80 isn't tcp/<port> or udp/<port>",
        ),
        (
            "bind=tcp/65536",
            "bind=tcp/65536 isn't tcp/<port> or udp/<port>",
        ),
        ("memory=256", "memory=256 isn't a size, such as 256MiB"),
        ("memory=0MiB", "memory=0MiB isn't a size, such as 256MiB"),
        (
            "memory=1.5GiB",
            "memory=1.5GiB isn't a size, such as 256MiB",
        ),
        ("cpu=0", "cpu=0 isn't a number of CPUs, such as 0.5 or 2"),
        (
            "cpu=0.001",
            "cpu=0.001 isn't a number of CPUs, such as 0.5 or 2",
        ),
        ("cpu=-1", "cpu=-1 isn't a number of CPUs, such as 0.5 or 2"),
        ("cpu=1.", "cpu=1. isn't a number of CPUs, such as 0.5 or 2"),
        ("cpu=.5", "cpu=.5 isn't a number of CPUs, such as 0.5 or 2"),
    ] {
        let text = format!("description=a program for the test\npath=/bin/x\nuser=1\n{line}\n");
        assert_eq!(parse("x", &text).unwrap_err(), why, "{line}");
    }
    let twice =
        "description=a program for the test\npath=/bin/x\nuser=1\nbind=tcp/80\nbind=tcp/80\n";
    assert_eq!(parse("x", twice).unwrap_err(), "bind=tcp/80 is named twice");
    // A plugin that mounts has no Landlock to fence it with.
    let mounting =
        "description=a program for the test\npath=/bin/x\nuser=1\nbind=tcp/80\nmounts=own\n";
    assert_eq!(
        parse("x", mounting).unwrap_err(),
        "bind= needs Landlock, which a plugin that mounts runs without"
    );
}

#[test]
fn a_boot_argument_belongs_to_its_full_name() {
    let prefix = env!("CLI");
    let other = format!(
        "console=tty0 node.console=plain x{prefix}.node.console=plain {prefix}.node.console.extra=plain {prefix}.node.watchdog=30"
    );
    assert_eq!(kernel::argument(&other, "node.console"), None);
    assert_eq!(kernel::argument(&other, "node.watchdog"), Some("30"));
    let line = format!("{other} {prefix}.node.console=plain\n");
    assert_eq!(kernel::argument(&line, "node.console"), Some("plain"));
    assert_eq!(kernel::argument(&line, "console"), None);
}

#[test]
fn a_declaration_says_what_it_asks_of_the_kernel() {
    let text = "description=a program for the test\npath=/bin/x\nuser=1\nkernel=CONFIG_DM_VERITY=y\nkernel=# CONFIG_MODULES is not set\nkernel=cmdline slab_nomerge or # CONFIG_SLAB_MERGE_DEFAULT is not set\n";
    let declaration = parse("x", text).unwrap();
    assert_eq!(declaration.encode(), declared(text));
    assert_eq!(
        declaration.kernel[1],
        kernel::Requirement::Option {
            name: "CONFIG_MODULES".to_owned(),
            value: "n".to_owned()
        }
    );
    for (line, why) in [
        (
            "kernel=DM_VERITY=y",
            "kernel=DM_VERITY=y: \"DM_VERITY=y\" is neither a config line nor cmdline <options>",
        ),
        (
            "kernel=cmdline",
            "kernel=cmdline: \"cmdline\" is neither a config line nor cmdline <options>",
        ),
    ] {
        let text = format!("description=a program for the test\npath=/bin/x\nuser=1\n{line}\n");
        assert_eq!(parse("x", &text).unwrap_err(), why, "{line}");
    }
    let twice = "description=a program for the test\npath=/bin/x\nuser=1\nkernel=CONFIG_IMA=y\nkernel=CONFIG_IMA=y\n";
    assert_eq!(
        parse("x", twice).unwrap_err(),
        "kernel=CONFIG_IMA=y is named twice"
    );
}

#[test]
fn a_requirement_holds_as_the_config_and_command_line_say() {
    use kernel::{Config, Requirement};
    let config = Config::parse(
        "CONFIG_IMA=y\n# CONFIG_MODULES is not set\nCONFIG_PANIC_TIMEOUT=0\nCONFIG_MODULE_SIG_HASH=\"sha512\"\n",
    );
    let cmdline = ["panic=-1", "slab_nomerge"];
    let holds = |line: &str| {
        Requirement::parse(line)
            .unwrap()
            .holds(Some(&config), &cmdline)
    };
    assert_eq!(holds("CONFIG_IMA=y"), Some(true));
    assert_eq!(holds("# CONFIG_MODULES is not set"), Some(true));
    // Absent is not set.
    assert_eq!(holds("# CONFIG_KEXEC is not set"), Some(true));
    assert_eq!(holds("CONFIG_IMA=m"), Some(false));
    assert_eq!(holds("CONFIG_PANIC_TIMEOUT=-1"), Some(false));
    assert_eq!(holds("CONFIG_MODULE_SIG_HASH=\"sha512\""), Some(true));
    assert_eq!(holds("cmdline slab_nomerge"), Some(true));
    assert_eq!(holds("cmdline hash_pointers=always"), Some(false));
    // Every option on the line, or else the config's.
    assert_eq!(
        holds("cmdline slab_nomerge hash_pointers=always"),
        Some(false)
    );
    assert_eq!(holds("cmdline init_on_free=1 or CONFIG_IMA=y"), Some(true));
    // Without the config, only the command line can be told.
    let unknown = |line: &str| Requirement::parse(line).unwrap().holds(None, &cmdline);
    assert_eq!(unknown("CONFIG_IMA=y"), None);
    assert_eq!(unknown("cmdline slab_nomerge"), Some(true));
    assert_eq!(unknown("cmdline init_on_free=1 or CONFIG_IMA=y"), None);
    assert_eq!(unknown("cmdline hash_pointers=always"), Some(false));
}

#[test]
fn what_was_asked_reads_back_as_written() {
    let text = "requirements:\n  - requirement: \"# CONFIG_MODULES is not set\"\n    from:\n      - kspp\n    away: true\n  - requirement: CONFIG_SECCOMP=y\n    from:\n      - init\n      - kspp\n  - requirement: cmdline hash_pointers=always\n    from:\n      - kspp\n";
    let asked = kernel::decode(text).unwrap();
    assert!(asked[0].away);
    assert_eq!(asked[1].sources, ["init", "kspp"]);
    assert_eq!(kernel::encode(&asked), text);
    assert!(kernel::decode("from kspp: CONFIG_IMA=y\n").is_err());
    assert!(kernel::decode("requirements:\n  - requirement: CONFIG_IMA=y\n").is_err());
}

#[test]
fn each_option_and_parameter_is_held_to_what_was_asked() {
    let asked = kernel::decode(
        "requirements:\n  - requirement: CONFIG_MODULES=y\n    from:\n      - init\n      - kernel\n  - requirement: \"# CONFIG_MODULES is not set\"\n    from:\n      - kspp\n    away: true\n  - requirement: cmdline slab_nomerge\n    from:\n      - kspp\n  - requirement: cmdline init_on_free=1 or CONFIG_INIT_ON_FREE_DEFAULT_ON=y\n    from:\n      - kspp\n  - requirement: cmdline nosmt\n    from:\n      - kspp\n    away: true\n",
    )
    .unwrap();
    let held = kernel::hold(&asked, "console=tty0 slab_nomerge panic=-1");
    assert_eq!(
        held.options["CONFIG_MODULES"],
        "wanted=y\nsources=init,kernel\naway=n from kspp\nactual=unverified at runtime\nholds=unverified\nsource=kernel"
    );
    assert_eq!(
        held.parameters["slab_nomerge"],
        "wanted=slab_nomerge\nsources=kspp\nactual=slab_nomerge\nholds=true\nsource=kernel"
    );
    assert_eq!(
        held.parameters["init_on_free"],
        "wanted=init_on_free=1 or CONFIG_INIT_ON_FREE_DEFAULT_ON=y\nsources=kspp\nactual=absent\nholds=unverified\nsource=kernel"
    );
    // A departure doesn't count against the condition.
    assert!(held.parameters["nosmt"].contains("away=yes"));
    assert!(held.status, "{}", held.reason);

    let missing = kernel::decode(
        "requirements:\n  - requirement: cmdline hash_pointers=always\n    from:\n      - kspp\n",
    )
    .unwrap();
    let held = kernel::hold(&missing, "hash_pointers=never");
    assert!(held.parameters["hash_pointers"].contains("actual=hash_pointers=never\nholds=false"));
    assert!(!held.status);
    assert_eq!(
        held.reason,
        "the command line lacks cmdline hash_pointers=always (kspp)"
    );
}

/// A wait names a condition, `<namespace>/<name>`, once; it is written
/// back as read.
#[test]
fn a_wait_names_a_condition_once() {
    let text = "description=a plugin for the test\npath=/bin/x\nuser=1500\nwait=storage/opened\n";
    let declaration = parse("x", text).unwrap();
    assert_eq!(declaration.waits, ["storage/opened"]);
    assert!(declaration.encode().contains("wait:\n  - storage/opened\n"));
    for wrong in [
        "wait=opened\n",
        "wait=storage/\n",
        "wait=a/b/c\n",
        "wait=storage/opened\n",
    ] {
        let refused = parse("x", &format!("{text}{wrong}")).unwrap_err();
        assert!(
            refused.contains("is not <namespace>/<condition>, or is named twice"),
            "{refused}"
        );
    }
    // Waits no declaration writes: a namespace holding `.`, a name holding
    // other than letters, digits, `-` and `_`.
    for odd in [
        "wait=net.x/ready\n",
        "wait=storage/open.ed\n",
        "wait=storage/open ed\n",
    ] {
        assert!(parse("x", &format!("{text}{odd}")).is_ok(), "{odd}");
    }
}

/// A board line names a line of a board's file, `<key>=<value>`, once; it
/// is written back as read, and held to a board's file as its own key and
/// value pairs, a key the board gives more than once matching any of them.
#[test]
fn a_board_line_names_a_line_of_a_boards_file() {
    let text = "description=a plugin for the test\npath=/bin/x\nuser=1500\nboard=tee=ree\nboard=extension=cuda\n";
    let declaration = parse("x", text).unwrap();
    assert_eq!(
        declaration.boards,
        [
            ("tee".to_owned(), "ree".to_owned()),
            ("extension".to_owned(), "cuda".to_owned())
        ]
    );
    assert!(
        declaration
            .encode()
            .ends_with("board:\n  tee: ree\n  extension: cuda\n")
    );
    let carried = "# a board\ntee: ree\nextension:\n  - fixture\n  - cuda\n";
    assert!(declaration.unmet_on(carried).is_empty());
    assert_eq!(
        declaration.unmet_on("extension:\n  - cuda\ntee: rpmb\n"),
        ["x needs board tee: ree, which this board does not carry"]
    );
    // A board line named twice is refused, as YAML refuses a key twice.
    let twice = format!("{}  tee: ree\n", declared(text));
    let refused = Declaration::parse("x", &twice).unwrap_err();
    assert!(refused.contains("twice"), "{refused}");
    // And one that isn't a map of the board's lines.
    let listed = declared(text).replace("board:\n  tee: ree\n", "board:\n  - tee\n");
    assert!(Declaration::parse("x", &listed).is_err());
}

/// What was asked of the kernel is written the same whatever order it
/// came in: the config options by name, then the command line's, each
/// one's sources by name.
#[test]
fn what_was_asked_is_written_in_one_order() {
    let asked = kernel::decode(
        "requirements:\n  - requirement: cmdline hash_pointers=always\n    from:\n      - kspp\n  - requirement: CONFIG_TEE=y\n    from:\n      - tee\n      - init\n  - requirement: \"# CONFIG_MODULES is not set\"\n    from:\n      - kspp\n    away: true\n",
    )
    .unwrap();
    let mut reversed = asked.clone();
    reversed.reverse();
    let written = "requirements:\n  - requirement: \"# CONFIG_MODULES is not set\"\n    from:\n      - kspp\n    away: true\n  - requirement: CONFIG_TEE=y\n    from:\n      - init\n      - tee\n  - requirement: cmdline hash_pointers=always\n    from:\n      - kspp\n";
    assert_eq!(kernel::encode(&asked), written);
    assert_eq!(kernel::encode(&reversed), written);
}

/// A declaration still in its old `key=value` form is refused, saying it
/// is not YAML: nothing reads the old form.
#[test]
fn an_old_declaration_is_refused_as_not_yaml() {
    let refused = Declaration::parse(
        "x",
        "description=a program for the test\npath=/bin/x\nuser=1500\n",
    )
    .unwrap_err();
    assert!(refused.starts_with("it is not YAML"), "{refused}");
}

/// A status file as init writes it reads back field for field, a value
/// holding a colon and a space, a hash sign or a leading dash too; and the
/// pid reads from it as from the record made from it.
#[test]
fn a_status_file_reads_back_as_init_wrote_it() {
    use crate::status::{encode, field};
    let fields = [
        ("program", "/bin/plugins/network".to_owned()),
        ("state", "running".to_owned()),
        ("pid", "42".to_owned()),
        ("restarts", "2".to_owned()),
        ("exit", "signal SIGKILL: core # dumped".to_owned()),
        ("cpu-max", "- max 100000".to_owned()),
    ];
    let text = encode(&fields);
    for (name, value) in &fields {
        assert_eq!(
            field(text.as_bytes(), name).as_deref(),
            Some(value.as_str()),
            "{text}"
        );
    }
    assert_eq!(field(b"pid=42\n", "pid"), None);
}

/// init's word on each module reads back as written: loaded, and failed
/// with why, a why holding a colon and a space too.
#[test]
fn the_modules_status_reads_back_as_init_wrote_it() {
    use crate::status::{Module, decode_modules, encode_modules};
    let modules = vec![
        Module {
            file: "/lib/modules/nvgpu.ko".to_owned(),
            loaded: true,
            reason: String::new(),
        },
        Module {
            file: "/lib/modules/broken.ko".to_owned(),
            loaded: false,
            reason: "it crashed as it loaded (signal: 11)".to_owned(),
        },
    ];
    assert_eq!(decode_modules(&encode_modules(&modules)), Ok(modules));
    assert!(decode_modules("/lib/modules/a.ko loaded\n").is_err());
}

/// The kernel plugin's read of a program's pid, from the record the node
/// program keeps, `node.Program.v1.state`, as the store holds it: its
/// fields in its description's order, its cause last.
#[test]
fn a_programs_pid_reads_from_its_record() {
    let record = b"program: /bin/plugins/network\nstate: running\npid: 42\nrestarts: 2\nexit: signal SIGKILL\ncgroup: /sys/fs/cgroup/network\nplugin: true\nsource: kernel\n";
    assert_eq!(crate::status::field(record, "pid").as_deref(), Some("42"));
    let restarting =
        b"program: /bin/plugins/network\nstate: restarting\nrestarts: 3\nsource: kernel\n";
    assert_eq!(crate::status::field(restarting, "pid"), None);
}

#[test]
fn the_store_bounds_its_series_in_its_declaration() {
    let text = "description: the store\npath: /bin/state\nuser: 1000\nseries:\n  window: 1h\n  points: \"200000\"\n";
    let declaration = Declaration::parse("state", text).unwrap();
    assert_eq!(declaration.series, Some((3600, 200_000)));
    let again = Declaration::parse("state", &declaration.encode()).unwrap();
    assert_eq!(again.series, declaration.series);
    for refused in [
        "  window: 1h\n",
        "  window: soon\n  points: \"2\"\n",
        "  span: 1h\n",
    ] {
        let text =
            format!("description: the store\npath: /bin/state\nuser: 1000\nseries:\n{refused}");
        assert!(Declaration::parse("state", &text).is_err(), "{refused}");
    }
}

/// A declaration's probe entries read as entries, and write back as read;
/// each is held to its keys, and to a type its declaration writes.
#[test]
fn a_declarations_probe_entries_read_and_write_back() {
    let start = "description: a plugin for the test\npath: /bin/x\nuser: 1500\ntype:\n  - node.Failure.v1.state\n  - node.Refused.v1.state\n";
    let entry = "reading:\n  - event: raw_syscalls/sys_exit\n    kind: count\n    by: program\n    when:\n      ret:\n        - EPERM\n        - EACCES\n    record: node.Failure.v1.state\n    about: what the kernel refused a program\n    field: refusals\n    value: measurement\n    description: system calls the program was refused in the last minute\n    limit:\n      over: \"0\"\n      fact: refused\n      description: whether the program was refused a system call in the last minute\n    keep: 32\n    as: node.Refused.v1.state\n";
    let declaration = parse("x", &format!("{start}{entry}")).unwrap();
    assert_eq!(declaration.readings.len(), 1);
    let read = &declaration.readings[0];
    assert_eq!(read.kind, crate::reading::Kind::Count);
    assert_eq!(read.by.as_deref(), Some("program"));
    assert_eq!(
        read.when,
        Some((
            "ret".to_owned(),
            vec!["EPERM".to_owned(), "EACCES".to_owned()]
        ))
    );
    assert_eq!(read.keep, Some((32, "node.Refused.v1.state".to_owned())));
    assert_eq!(
        parse("x", &declaration.encode()).unwrap().readings,
        declaration.readings
    );
    let span = "reading:\n  - event: block/block_rq_issue\n    kind: span\n    until: block/block_rq_complete\n    on:\n      - dev\n      - sector\n    by: dev\n    record: node.Failure.v1.state\n    about: a test\n    field: waits\n    value: measurement\n    description: requests done\n    limit:\n      over: 100ms\n      fact: slow\n      description: whether one took over 100 ms\n";
    assert!(parse("x", &format!("{start}{span}")).is_ok());
    let shown = entry
        .replace(
            "      description: whether the program was refused a system call in the last minute\n",
            "      description: whether the program was refused a system call in the last minute\n      shown: while\n",
        )
        .replace("    as: node.Refused.v1.state\n", "    as: node.Refused.v1.state\n    since: loaded\n");
    let read = parse("x", &format!("{start}{shown}")).unwrap();
    assert!(read.readings[0].limit.as_ref().unwrap().while_holds && read.readings[0].since_loaded);
    assert_eq!(parse("x", &read.encode()).unwrap().readings, read.readings);
    let timed = parse(
        "x",
        &format!("{start}ring: 64KiB\nevery: 1s\nwindow: 1m\n{entry}"),
    )
    .unwrap();
    assert_eq!(
        (timed.ring, timed.every, timed.window),
        (Some(64 << 10), Some(1_000), Some(60_000))
    );
    assert_eq!(parse("x", &timed.encode()).unwrap(), timed);
    assert!(parse("x", &format!("{start}every: soon\n")).is_err());
    let shared = entry
        .replace(
            "      over: \"0\"\n",
            "      share: 1/100\n      of: calls\n",
        )
        .replace(
            "    as: node.Refused.v1.state\n",
            "    as: node.Refused.v1.state\n    saved: no\n    quiet: 10s\n",
        );
    let read = parse("x", &format!("{start}{shared}")).unwrap();
    assert_eq!(read.readings[0].quiet.as_deref(), Some("10s"));
    assert_eq!(parse("x", &read.encode()).unwrap().readings, read.readings);
    for (bad, why) in [
        (
            entry.replace("record: node.Failure", "record: node.Other"),
            "isn't a type",
        ),
        (
            entry.replace("kind: count", "kind: sum"),
            "isn't count, last or span",
        ),
        (
            entry.replace("value: measurement", "value: guess"),
            "isn't fact or measurement",
        ),
        (
            entry.replace("    keep: 32\n", ""),
            "keep and as come together",
        ),
        (
            entry.replace("event: raw_syscalls/sys_exit", "event: sys_exit"),
            "isn't <category>/<name>",
        ),
        (
            entry.replace("    by: program\n", "    by: program\n    color: red\n"),
            "color isn't a key",
        ),
        (
            entry.replace(
                "    description: system calls the program was refused in the last minute\n",
                "",
            ),
            "gives its description",
        ),
        (
            entry.replace(
                "    as: node.Refused.v1.state\n",
                "    as: node.Refused.v1.state\n    saved: yes\n",
            ),
            "saved yes isn't taken yet",
        ),
        (
            entry.replace("      over: \"0\"\n", "      share: 1/0\n      of: calls\n"),
            "isn't <n>/<m>",
        ),
        (
            entry.replace(
                "      over: \"0\"\n",
                "      over: \"0\"\n      under: \"9\"\n",
            ),
            "under isn't a key a limit has",
        ),
        (
            span.replace("    until: block/block_rq_complete\n", ""),
            "names its until",
        ),
        (
            format!("{entry}{}", &entry["reading:\n".len()..]),
            "fed twice",
        ),
    ] {
        let refused = parse("x", &format!("{start}{bad}")).unwrap_err();
        assert!(refused.contains(why), "{why}: {refused}");
    }
}

/// sys_exit's format, as the kernel writes it.
const SYS_EXIT: &str = "name: sys_exit\nID: 21\nformat:\n\tfield:unsigned short common_type;\toffset:0;\tsize:2;\tsigned:0;\n\tfield:long id;\toffset:8;\tsize:8;\tsigned:1;\n\tfield:long ret;\toffset:16;\tsize:8;\tsigned:1;\n";
/// netif_receive_skb's, a link's name located.
const RECEIVED: &str = "name: netif_receive_skb\nformat:\n\tfield:void * skbaddr;\toffset:8;\tsize:8;\tsigned:0;\n\tfield:unsigned int len;\toffset:16;\tsize:4;\tsigned:0;\n\tfield:__data_loc char[] name;\toffset:20;\tsize:4;\tsigned:0;\n";
/// kfree_skb's, its reason printed by name.
const DROPPED: &str = "name: kfree_skb\nformat:\n\tfield:enum skb_drop_reason reason;\toffset:28;\tsize:4;\tsigned:0;\nprint fmt: \"reason: %s\", __print_symbolic(REC->reason, { 2, \"NOT_SPECIFIED\" }, { 3, \"NO_SOCKET\" })\n";

/// Entries become slot jobs, each of its kind in the entries' order: its
/// fields found by name in the format, its `when` values from the kernel's
/// names, its key's kind from the field's declaration.
#[test]
fn entries_become_slot_jobs_by_name() {
    use crate::jobs::{COUNTS, LAST_BASE, jobs};
    let entries = "reading:\n  - event: raw_syscalls/sys_exit\n    kind: count\n    by: program\n    when:\n      ret:\n        - EPERM\n        - EACCES\n    record: node.Failure.v1.state\n    about: what the kernel refused a program\n    field: refusals\n    value: measurement\n    description: refused\n  - event: net/netif_receive_skb\n    kind: count\n    by: name\n    record: node.Failure.v1.state\n    field: received\n    value: measurement\n    description: received\n  - event: skb/kfree_skb\n    kind: last\n    by: reason\n    when:\n      reason:\n        - NO_SOCKET\n    record: node.Failure.v1.state\n    field: reason\n    value: fact\n    description: the last reason\n";
    let declaration = parse(
        "x",
        &format!(
            "description: x\npath: /bin/x\nuser: 1500\ntype:\n  - node.Failure.v1.state\n{entries}"
        ),
    )
    .unwrap();
    let formats = |event: &str| -> Option<String> {
        match event {
            "raw_syscalls/sys_exit" => Some(SYS_EXIT.to_owned()),
            "net/netif_receive_skb" => Some(RECEIVED.to_owned()),
            "skb/kfree_skb" => Some(DROPPED.to_owned()),
            _ => None,
        }
    };
    let jobs = jobs(&declaration.readings, &formats).unwrap();
    let word =
        |config: &[u8], at: usize| u32::from_le_bytes(config[at..at + 4].try_into().unwrap());
    let long =
        |config: &[u8], at: usize| i64::from_le_bytes(config[at..at + 8].try_into().unwrap());
    assert_eq!(
        jobs.iter()
            .map(|j| (j.slot, j.program.as_str()))
            .collect::<Vec<_>>(),
        [(0, "count0"), (1, "count1"), (LAST_BASE, "last0")]
    );
    // Refusals: by program, when ret is -EPERM or -EACCES.
    let refused = &jobs[0].config;
    assert_eq!(word(refused, 0), 1);
    assert_eq!(
        (word(refused, 20), word(refused, 24), word(refused, 28)),
        (16, 8, 2)
    );
    assert_eq!((long(refused, 32), long(refused, 40)), (-1, -13));
    // Received: by the located name.
    assert_eq!(
        (word(&jobs[1].config, 0), word(&jobs[1].config, 4)),
        (3, 20)
    );
    // The last reason: by reason, a number, NO_SOCKET by the format's name.
    let reason = &jobs[2].config;
    assert_eq!(
        (word(reason, 0), word(reason, 12), long(reason, 32)),
        (2, 28, 3)
    );
    // A field the event hasn't, or a name the kernel hasn't, is refused,
    // naming the entry.
    let bad = declaration.readings[0].clone();
    for (field, value, why) in [
        ("errno", "EPERM", "no field errno"),
        ("ret", "EWHAT", "EWHAT isn't a name"),
    ] {
        let mut entry = bad.clone();
        entry.when = Some((field.to_owned(), vec![value.to_owned()]));
        let refused = jobs_of(&[entry], &formats).unwrap_err();
        assert!(
            refused.contains("reading 0") && refused.contains(why),
            "{refused}"
        );
    }
    // More count entries than the probes hold.
    let many: Vec<_> = (0..=COUNTS)
        .map(|_| declaration.readings[1].clone())
        .collect();
    let refused = jobs_of(&many, &formats).unwrap_err();
    assert!(refused.contains("hold 48 count readings"), "{refused}");
}

fn jobs_of(
    readings: &[crate::reading::Reading],
    formats: &dyn Fn(&str) -> Option<String>,
) -> Result<Vec<crate::jobs::Job>, String> {
    crate::jobs::jobs(readings, formats)
}

/// A declaration's reach reads and writes back, and a program it names that
/// no declaration is shows in `unreached`.
#[test]
fn a_reach_names_programs_and_one_not_there_is_unreached() {
    let server = parse(
        "server",
        "description: a server\npath: /bin/server\nuser: 1500\n",
    )
    .unwrap();
    let caller = parse(
        "caller",
        "description: a caller\npath: /bin/caller\nuser: 1501\nreach:\n  - server\n  - absent\n",
    )
    .unwrap();
    assert_eq!(caller.reach, ["server", "absent"]);
    assert_eq!(
        parse("caller", &caller.encode()).unwrap().reach,
        caller.reach
    );
    let gaps = crate::satisfied::unreached(&[server, caller]);
    assert_eq!(gaps, [("caller".to_owned(), "absent".to_owned())]);
    assert_eq!(
        crate::satisfied::unreached_said(&gaps[0]),
        "caller reaches absent, which no program is"
    );
    assert!(
        parse(
            "x",
            "description: a\npath: /bin/x\nuser: 1503\nreach:\n  - a/b\n"
        )
        .is_err()
    );
}

/// Every refusal of a probe entry, its limit and the list it's in, by its
/// words: none can change or vanish unseen. Each case is one entry, or the
/// list's whole text, and the words its refusal must hold.
#[test]
fn every_probe_entry_refusal_is_said() {
    const HEAD: &str = "description: a plugin for the test\npath: /bin/x\nuser: 1500\ntype:\n  - node.Failure.v1.state\n";
    const ENTRY: &str = "  - event: raw_syscalls/sys_exit\n    kind: count\n    record: node.Failure.v1.state\n    about: what the kernel refused a program\n    field: refusals\n    value: measurement\n    description: refusals in the last minute\n";
    const SPAN: &str = "  - event: sched/sched_waking\n    kind: span\n    record: node.Failure.v1.state\n    about: what the kernel refused a program\n    field: waits\n    value: measurement\n    description: waits\n";
    let with = |extra: &str| format!("reading:\n{ENTRY}{extra}");
    let without = |key: &str| {
        let kept: String = ENTRY
            .lines()
            .filter(|line| {
                !line
                    .trim_start()
                    .trim_start_matches("- ")
                    .starts_with(&format!("{key}:"))
            })
            .map(|line| format!("{line}\n"))
            .collect();
        // The first line carries the list's dash: keep it on what's left.
        let kept = if key == "event" {
            kept.replacen("    kind:", "  - kind:", 1)
        } else {
            kept
        };
        format!("reading:\n{kept}")
    };
    let replaced = |key: &str, value: &str| {
        let kept: String = ENTRY
            .lines()
            .map(|line| {
                let bare = line.trim_start().trim_start_matches("- ");
                if bare.starts_with(&format!("{key}:")) {
                    let lead = &line[..line.len() - bare.len()];
                    format!("{lead}{key}: {value}\n")
                } else {
                    format!("{line}\n")
                }
            })
            .collect();
        format!("reading:\n{kept}")
    };
    let cases: Vec<(String, &str)> = vec![
        (
            "reading: some text\n".to_owned(),
            "reading is a list of entries",
        ),
        (
            "reading:\n  - some text\n".to_owned(),
            "an entry is a map of its keys",
        ),
        (with("    colour: red\n"), "colour isn't a key an entry has"),
        (without("event"), "an entry gives its event, as text"),
        (
            replaced("event", "\n      - one: two"),
            "event lists tracepoints",
        ),
        (
            replaced("event", "sys_exit"),
            "event sys_exit isn't <category>/<name>",
        ),
        (without("kind"), "an entry gives its kind, as text"),
        (
            replaced("kind", "gauge"),
            "kind gauge isn't count, last or span",
        ),
        (with("    add: Bytes\n"), "add Bytes isn't a field's name"),
        (
            replaced("kind", "last") + "    add: bytes\n",
            "only a count adds a field",
        ),
        (without("record"), "an entry gives its record, as text"),
        (
            replaced("record", "node.refusal.v1.state"),
            "record node.refusal.v1.state isn't a state record's type",
        ),
        (without("field"), "an entry gives its field, as text"),
        (
            replaced("field", "Refusals"),
            "field Refusals isn't a field's name",
        ),
        (without("value"), "an entry gives its value, as text"),
        (
            replaced("value", "reading"),
            "value reading isn't fact or measurement",
        ),
        (
            without("description"),
            "an entry gives its description, as text",
        ),
        (
            with("    by: Program\n"),
            "by Program isn't a field's name or program",
        ),
        (with("    when: ret\n"), "when is a map"),
        (
            with("    when:\n      ret: EPERM\n      errno: EPERM\n"),
            "when is one field and its values",
        ),
        (
            with("    when:\n      ret:\n        one: two\n"),
            "when lists texts",
        ),
        (
            with("    when:\n      ret:\n        - one: two\n"),
            "when lists texts",
        ),
        (
            with(
                "    when:\n      ret:\n        - A\n        - B\n        - C\n        - D\n        - E\n",
            ),
            "when holds one to four values",
        ),
        (with("    limit: some\n"), "limit is a map"),
        (
            with("    limit:\n      fact: refused\n      description: refused\n"),
            "a limit gives over, or share and of",
        ),
        (
            with("    limit:\n      over: many\n      fact: refused\n      description: refused\n"),
            "limit over many isn't a count, or a duration for a span",
        ),
        (
            with(
                "    limit:\n      share: half\n      of: calls\n      fact: refused\n      description: refused\n",
            ),
            "limit share half isn't <n>/<m>",
        ),
        (
            with(
                "    limit:\n      share: 1/0\n      of: calls\n      fact: refused\n      description: refused\n",
            ),
            "limit share 1/0 isn't <n>/<m>",
        ),
        (
            with(
                "    limit:\n      share: 1/100\n      fact: refused\n      description: refused\n",
            ),
            "a limit gives its of",
        ),
        (
            with(
                "    limit:\n      share: 1/100\n      of: Calls\n      fact: refused\n      description: refused\n",
            ),
            "the limit's of Calls isn't a field's name",
        ),
        (
            with(
                "    limit:\n      over: \"0\"\n      fact: refused\n      description: refused\n      colour: red\n",
            ),
            "colour isn't a key a limit has",
        ),
        (
            with("    limit:\n      over: \"0\"\n      description: refused\n"),
            "a limit gives its fact",
        ),
        (
            with(
                "    limit:\n      over: \"0\"\n      fact: Refused\n      description: refused\n",
            ),
            "the limit's fact Refused isn't a field's name",
        ),
        (
            with(
                "    limit:\n      over: \"0\"\n      fact: refused\n      description: refused\n      shown: always\n",
            ),
            "shown always isn't while",
        ),
        (
            with("    limit:\n      over: \"0\"\n      fact: refused\n"),
            "a limit gives its description",
        ),
        (with("    on:\n      one: two\n"), "on lists fields"),
        (with("    on:\n      - one: two\n"), "on lists fields"),
        (
            format!("reading:\n{SPAN}"),
            "a span names its until event and the fields it's matched on",
        ),
        (
            with("    until: sched/sched_switch\n"),
            "only a span has until",
        ),
        (with("    on: pid\n"), "only a span has on"),
        (with("    keep: 32\n"), "keep and as come together"),
        (
            with("    keep: 0\n    as: node.Refused.v1.state\n"),
            "keep 0 isn't a count of events",
        ),
        (
            with("    keep: 32\n    as: refused\n"),
            "as refused isn't a state record's type",
        ),
        (
            with("    quiet: soon\n"),
            "quiet soon isn't a duration, such as 10s",
        ),
        (
            replaced("kind", "last") + "    since: loaded\n",
            "only a count is kept since the probes loaded",
        ),
        (with("    since: boot\n"), "since boot isn't loaded"),
        (
            with("    keep: 32\n    as: node.Refused.v1.state\n    quiet: 10s\n    saved: yes\n"),
            "saved yes isn't taken yet",
        ),
        (with("    saved: maybe\n"), "saved maybe isn't yes or no"),
        (
            format!(
                "reading:\n{ENTRY}{}",
                ENTRY.replace("    about: what the kernel refused a program\n", "")
            ),
            "node.Failure.v1.state's refusals is fed twice",
        ),
        (
            format!(
                "reading:\n{}",
                ENTRY.replace("    about: what the kernel refused a program\n", "")
            ),
            "the first entry of node.Failure.v1.state says what it is, about",
        ),
        (
            format!(
                "reading:\n{ENTRY}{}",
                ENTRY.replace("field: refusals", "field: others")
            ),
            "node.Failure.v1.state says what it is once, on its first entry",
        ),
        (
            format!(
                "reading:\n{}    limit:\n      over: \"0\"\n      fact: refused\n      description: refused\n      shown: while\n{}    limit:\n      over: \"0\"\n      fact: others_refused\n      description: refused\n      shown: while\n",
                ENTRY,
                ENTRY
                    .replace("    about: what the kernel refused a program\n", "")
                    .replace("field: refusals", "field: others")
            ),
            "says shown: while twice; once a record",
        ),
    ];
    for (entries, words) in &cases {
        match parse("x", &format!("{HEAD}{entries}")) {
            Ok(_) => panic!("taken, though it should say {words:?}:\n{entries}"),
            Err(said) => assert!(
                said.contains(words),
                "said {said:?}, not {words:?}:\n{entries}"
            ),
        }
    }
    // saved: no is taken, and the entry it's on as it was.
    assert!(parse("x", &format!("{HEAD}{}", with("    saved: no\n"))).is_ok());
}

/// A bad size names the key it was given for.
#[test]
fn a_bad_ring_names_ring() {
    let said = parse(
        "x",
        "description: a plugin for the test\npath: /bin/x\nuser: 1500\nring: lots\n",
    )
    .unwrap_err();
    assert!(said.contains("ring=lots isn't a size"), "{said}");
}

/// Every refusal a declaration's own keys around its probes give, by their
/// words: an entry's record, or its kept records, of a type it doesn't
/// write; a bad every, window and probe line.
#[test]
fn every_probe_declaration_refusal_is_said() {
    const HEAD: &str = "description: a plugin for the test\npath: /bin/x\nuser: 1500\ntype:\n  - node.Failure.v1.state\n";
    const ENTRY: &str = "reading:\n  - event: raw_syscalls/sys_exit\n    kind: count\n    record: node.Failure.v1.state\n    about: what the kernel refused a program\n    field: refusals\n    value: measurement\n    description: refusals in the last minute\n";
    let cases: Vec<(String, &str)> = vec![
        (
            format!(
                "{HEAD}{}",
                ENTRY.replace("record: node.Failure", "record: node.Other")
            ),
            "reading: node.Other.v1.state isn't a type its declaration writes",
        ),
        (
            format!("{HEAD}{ENTRY}    keep: 32\n    as: node.Refused.v1.state\n"),
            "reading: node.Refused.v1.state isn't a type its declaration writes",
        ),
        (
            format!("{HEAD}every: soon\n"),
            "every=soon isn't a duration, such as 1s or 1m",
        ),
        (
            format!("{HEAD}window: 0s\n"),
            "window=0s isn't a duration, such as 1s or 1m",
        ),
        (
            format!("{HEAD}probe:\n  - sample\n"),
            "probe=sample isn't <program>:<category>/<name>",
        ),
        (
            format!("{HEAD}probe:\n  - sample:sys_exit\n"),
            "probe=sample:sys_exit isn't <program>:<category>/<name>",
        ),
        (
            format!("{HEAD}probe:\n  - \":raw_syscalls/sys_exit\"\n"),
            "probe=:raw_syscalls/sys_exit isn't <program>:<category>/<name>",
        ),
    ];
    for (text, words) in &cases {
        match parse("x", text) {
            Ok(_) => panic!("taken, though it should say {words:?}:\n{text}"),
            Err(said) => assert!(
                said.contains(words),
                "said {said:?}, not {words:?}:\n{text}"
            ),
        }
    }
}

/// A made-up tracepoint's format with every kind of field a load can
/// refuse: a number, one too wide to key by, an array, and three numbers to
/// match a span on.
const FIELDS: &str = "name: fields\nformat:\n\tfield:long id;\toffset:8;\tsize:8;\tsigned:1;\n\tfield:__u128 big;\toffset:16;\tsize:16;\tsigned:0;\n\tfield:char comm[16];\toffset:32;\tsize:16;\tsigned:0;\n\tfield:int a;\toffset:48;\tsize:4;\tsigned:1;\n\tfield:int b;\toffset:52;\tsize:4;\tsigned:1;\n\tfield:int c;\toffset:56;\tsize:4;\tsigned:1;\n";

/// Every refusal of an entry as the probes load it, by its words: an event
/// with no format, a field its event hasn't, one it can't be kept by, one
/// that isn't a number where one is added or filtered on, a name the kernel
/// hasn't, a span matched on three fields, and one reading more than the
/// probes hold.
#[test]
fn every_probe_load_refusal_is_said() {
    use crate::jobs::{COUNTS, jobs};
    const HEAD: &str =
        "description: x\npath: /bin/x\nuser: 1500\ntype:\n  - node.Failure.v1.state\n";
    let entry = |extra: &str, field: &str, first: bool| {
        format!(
            "  - event: test/fields\n    kind: count\n    record: node.Failure.v1.state\n{}    field: {field}\n    value: measurement\n    description: d\n{extra}",
            if first { "    about: x\n" } else { "" }
        )
    };
    let span = |until: &str, on: &str| {
        format!(
            "  - event: test/fields\n    kind: span\n    until: {until}\n    on:\n{on}    record: node.Failure.v1.state\n    about: x\n    field: waits\n    value: measurement\n    description: d\n"
        )
    };
    let formats =
        |event: &str| -> Option<String> { (event == "test/fields").then(|| FIELDS.to_owned()) };
    let many: String = (0..=COUNTS)
        .map(|n| entry("", &format!("f{n}"), n == 0))
        .collect();
    let cases: Vec<(String, &str)> = vec![
        (
            entry("", "refusals", true).replace("event: test/fields", "event: test/none"),
            "test/none has no format",
        ),
        (span("test/none", "      - a\n"), "test/none has no format"),
        (
            entry("    by: nothere\n", "refusals", true),
            "its event has no field nothere",
        ),
        (
            entry("    by: big\n", "refusals", true),
            "big isn't a field a reading can be kept by",
        ),
        (
            entry("    add: comm\n", "refusals", true),
            "comm isn't a number",
        ),
        (
            entry("    when:\n      comm:\n        - x\n", "refusals", true),
            "when comm isn't a number",
        ),
        (
            entry(
                "    when:\n      id:\n        - ENOTHING\n",
                "refusals",
                true,
            ),
            "when id: ENOTHING isn't a name the kernel has, or a number",
        ),
        (
            span("test/fields", "      - a\n      - b\n      - c\n"),
            "a span matches on at most two fields",
        ),
        (many, "readings, and this is one more"),
    ];
    for (entries, words) in &cases {
        let declaration = parse("x", &format!("{HEAD}reading:\n{entries}"))
            .unwrap_or_else(|why| panic!("{why}:\n{entries}"));
        match jobs(&declaration.readings, &formats) {
            Ok(_) => panic!("loaded, though it should say {words:?}:\n{entries}"),
            Err(said) => assert!(
                said.contains(words),
                "said {said:?}, not {words:?}:\n{entries}"
            ),
        }
    }
}

/// Every declaration, `series`, reading-entry, and limit key is described
/// in its const table, every key `encode()` emits is in its table, and the
/// parsers look up each key in its table first.
#[test]
fn every_declaration_reading_and_limit_key_is_described_and_checked_first() {
    for table in [KEYS, SERIES_KEYS, reading::KEYS, reading::LIMIT_KEYS] {
        assert!(!table.is_empty());
        for row in table {
            assert!(!row.name.trim().is_empty());
            assert!(!row.description.trim().is_empty(), "{}", row.name);
        }
    }
    for list_key in LISTS {
        assert!(has_key(KEYS, list_key), "{list_key} missing from KEYS");
    }
    for special in [BOARD, SERIES, READING] {
        assert!(has_key(KEYS, special), "{special} missing from KEYS");
    }

    // Build a declaration exercising every encoded key and tie it back to
    // the const tables.
    let full = Declaration {
        name: "full".to_owned(),
        description: "exercises every key".to_owned(),
        serves: vec!["node.Report.v1.state".into()],
        cleanup: vec!["node.Check.v1.condition".into()],
        path: "/extensions/lab/bin/full".to_owned(),
        args: vec!["--flag".to_owned()],
        user: 1500,
        groups: vec!["disk".to_owned()],
        capabilities: vec!["NET_ADMIN".to_owned()],
        judges: vec!["node".to_owned()],
        prerequisites: vec!["node.Check.v1.condition".into()],
        types: vec![
            ("node".to_owned(), "node.Verdict.v1.state".to_owned()),
            ("node".to_owned(), "node.Check.v1.condition".to_owned()),
            ("node".to_owned(), "node.Failure.v1.state".to_owned()),
            ("node".to_owned(), "node.Refused.v1.state".to_owned()),
        ],
        namespaces: vec!["node".to_owned()],
        probes: Some("/lib/probes/full.o".to_owned()),
        probe: vec![(
            "count0".to_owned(),
            "raw_syscalls".to_owned(),
            "sys_exit".to_owned(),
        )],
        permissions: vec!["r:node".to_owned()],
        writable: vec!["/run/node/run/full".to_owned()],
        unguarded: vec!["/run/node/unguarded/full".to_owned()],
        sandbox: vec!["/proc/self/task".to_owned()],
        bind: vec![Port::Tcp(8080)],
        memory: Some(256 << 20),
        cpu: Some(CPU_PERIOD / 2),
        mounts: Mounts::No,
        early: true,
        extension: Some("lab".to_owned()),
        delegate: true,
        kernel: vec![kernel::Requirement::parse("CONFIG_IMA=y").unwrap()],
        waits: vec!["storage/opened".to_owned()],
        boards: vec![("tee".to_owned(), "ree".to_owned())],
        series: Some((3600, 1000)),
        reach: vec!["state".to_owned()],
        readings: vec![reading::Reading {
            events: vec!["raw_syscalls/sys_exit".to_owned()],
            kind: reading::Kind::Count,
            add: Some("ret".to_owned()),
            by: Some("program".to_owned()),
            when: Some(("ret".to_owned(), vec!["EPERM".to_owned()])),
            record: "node.Failure.v1.state".to_owned(),
            about: Some("what was refused".to_owned()),
            field: "refusals".to_owned(),
            nature: reading::Nature::Measurement,
            unit: Some("calls".to_owned()),
            description: "refused calls".to_owned(),
            limit: Some(reading::Limit {
                bound: reading::Bound::Over("0".to_owned()),
                fact: "refused".to_owned(),
                description: "whether any were refused".to_owned(),
                while_holds: true,
            }),
            until: None,
            on: Vec::new(),
            keep: Some((16, "node.Refused.v1.state".to_owned())),
            since_loaded: true,
            quiet: Some("10s".to_owned()),
        }],
        ring: Some(64 << 10),
        every: Some(1_000),
        window: Some(60_000),
    };
    let encoded = full.encode();
    let parsed = Declaration::parse("full", &encoded).unwrap();
    assert_eq!(parsed.encode(), encoded);
    let (_, doc) = yaml::parse(&encoded).unwrap().pop().unwrap();
    let yaml::Value::Map(top) = doc else {
        panic!("encoded declaration isn't a map");
    };
    for (key, val) in &top {
        assert!(
            has_key(KEYS, key),
            "encoded top key `{key}` missing from KEYS"
        );
        if key == SERIES
            && let yaml::Value::Map(series_entries) = val
        {
            for (k, _) in series_entries {
                assert!(
                    has_key(SERIES_KEYS, k),
                    "encoded series key `{k}` missing from SERIES_KEYS"
                );
            }
        }
        if key == READING
            && let yaml::Value::List(items) = val
        {
            for item in items {
                let yaml::Value::Map(entry) = item else {
                    continue;
                };
                for (k, v) in entry {
                    assert!(
                        has_key(reading::KEYS, k),
                        "encoded reading key `{k}` missing from reading::KEYS"
                    );
                    if k == "limit"
                        && let yaml::Value::Map(limit_entries) = v
                    {
                        for (lk, _) in limit_entries {
                            assert!(
                                has_key(reading::LIMIT_KEYS, lk),
                                "encoded limit key `{lk}` missing from reading::LIMIT_KEYS"
                            );
                        }
                    }
                }
            }
        }
    }

    // Unknown keys are refused by table lookup FIRST, regardless of YAML shape.
    for unknown in [
        "description: x\npath: /bin/x\nuser: 1\nbogus: yes\n",
        "description: x\npath: /bin/x\nuser: 1\nbogus:\n  - a\n",
        "description: x\npath: /bin/x\nuser: 1\nbogus:\n  a: b\n",
    ] {
        assert_eq!(
            Declaration::parse("x", unknown).unwrap_err(),
            "bogus is no key of a declaration"
        );
    }
    // Unknown limit key is caught BEFORE checking over/share, proving table-first lookup.
    let bad_limit = "description: x\npath: /bin/x\nuser: 1\ntype:\n  - node.Failure.v1.state\nreading:\n  - event: raw_syscalls/sys_exit\n    kind: count\n    record: node.Failure.v1.state\n    about: x\n    field: refusals\n    value: measurement\n    description: d\n    limit:\n      bogus: 1\n";
    assert_eq!(
        Declaration::parse("x", bad_limit).unwrap_err(),
        "reading 0: bogus isn't a key a limit has"
    );
}

#[test]
fn probe_decisions() {
    use std::fmt::Write as _;
    let mut rows = String::from("catalog\treading\tretained\tadmit\n");
    for (i, facet) in [".state", ".result", ".telemetry", ""].iter().enumerate() {
        let reading = format!("lab.remote.Gauge.v2{facet}");
        let event = format!("lab.remote.Event.v1{facet}");
        let choices = |ty: &str| {
            [
                ("exact", ty.to_owned()),
                ("parent", format!("lab/{ty}")),
                ("other", format!("{ty}Other")),
            ]
        };
        let text = |source: &str, kept: &str, out: &str, target: &str| {
            format!(
                "description: a program\npath: /bin/x\nuser: 1500\ntype:\n  - {source}\n  - {kept}\nreading:\n  - event: raw_syscalls/sys_exit\n    kind: count\n    record: {out}\n    about: a gauge\n    field: readings\n    value: measurement\n    description: samples\n    keep: 32\n    as: {target}\n"
            )
        };
        for (r, source) in choices(&reading) {
            for (k, kept) in choices(&event) {
                let parsed = Declaration::parse("probe", &text(&source, &kept, &reading, &event));
                let admit = parsed.is_ok();
                assert_eq!(
                    admit,
                    r == "exact" && k == "exact",
                    "{reading} {source} {kept} {parsed:?}"
                );
                if let Ok(probe) = parsed {
                    probe.check_roles().unwrap();
                    assert_eq!(Declaration::parse("probe", &probe.encode()).unwrap(), probe);
                }
                writeln!(rows, "{}\t{r}\t{k}\t{admit}", i + 1).unwrap();
            }
        }
        for invalid in [
            "lab.remote.Gauge.v1.schema",
            "lab.remote.Gauge.v1.series",
            "lab.remote.Gauge.v1.spec",
            "lab.remote.Gauge.v4294967296",
        ] {
            assert!(Declaration::parse("probe", &text(invalid, &event, invalid, &event)).is_err());
            assert!(
                Declaration::parse("probe", &text(&reading, invalid, &reading, invalid)).is_err()
            );
        }
    }
    if let Some(out) = std::env::var_os("PROBE_OUT") {
        std::fs::write(out, rows).unwrap();
    }
}

#[test]
fn cleanup_is_an_exact_readable_type_separate_from_writer_claims() {
    let program = |fields: &str| {
        parse(
            "mirror",
            &format!("description=mirrors a report\npath=/bin/test\nuser=1500\n{fields}"),
        )
    };
    let d = program("cleanup=garden.Light.v1.state\npermission=r:garden.Light").unwrap();
    d.check_roles().unwrap();
    assert_eq!(d.cleanup, ["garden.Light.v1.state"]);
    assert!(d.types.is_empty());
    assert_eq!(Declaration::parse("mirror", &d.encode()).unwrap(), d);
    for bad in [
        "cleanup=garden.Light",
        "cleanup=garden.Light.v1.state",
        "cleanup=garden.Light.v1.state\npermission=r:other.Light",
        "cleanup=garden.Light.v1.state\ncleanup=garden.Light.v1.state\npermission=r",
    ] {
        assert!(program(bad).and_then(|d| d.check_roles()).is_err(), "{bad}");
    }
}

#[test]
fn a_direct_answer_requires_the_exact_kind_and_a_reachable_socket() {
    let source = "description=serves a reading\npath=/bin/meter\nuser=1001\n";
    let output = "serves=garden.Light.v1.state\n";
    let meter = parse("meter", &format!("{source}{output}")).unwrap();
    assert_eq!(meter.serves, ["garden.Light.v1.state"]);
    assert!(meter.types.is_empty() && meter.namespaces.is_empty() && meter.permissions.is_empty());
    assert_eq!(meter, Declaration::parse("meter", &meter.encode()).unwrap());
    for malformed in ["serves=garden\n", "serves=garden.Light\n", output] {
        assert!(parse("meter", &format!("{source}{output}{malformed}")).is_err());
    }
    let duplicate = parse(
        "meter",
        &format!("{source}{output}type=garden.Light.v1.state\n"),
    )
    .unwrap();
    assert!(duplicate.check_roles().is_err());

    let holds = |request: &str| {
        let consumer = parse(
            "reader",
            &format!("description=reads a meter\npath=/bin/reader\nuser=1002\n{request}"),
        )
        .unwrap();
        let (programs, _) = satisfied::programs(&[meter.clone(), consumer]);
        satisfied::satisfied(&programs).is_empty()
    };
    assert!(holds("permission=r:garden.Light\nreach=meter\n"));
    assert!(!holds("permission=r:garden.Light\n"));
    for other in [
        "permission=r:garden",
        "permission=r:garden.Moisture",
        "permission=r:garden.other.Light",
        "wait=garden/ready",
    ] {
        assert!(!holds(&format!("{other}\nreach=meter\n")));
    }
}
