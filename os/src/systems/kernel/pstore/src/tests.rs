// SPDX-License-Identifier: MPL-2.0

use super::*;

fn part(file: &str, seconds: u64, text: &str) -> Part {
    Part {
        file: file.to_owned(),
        time: SystemTime::UNIX_EPOCH + Duration::from_secs(seconds),
        bytes: text.as_bytes().to_vec(),
    }
}

#[test]
fn a_dump_is_put_back_together_from_its_parts() {
    let parts = vec![
        part(
            "dmesg-efi_pstore-179759038401001",
            1_797_590_384,
            "Oops#1 Part1\n<4>[   12.5] CPU: 3 UID: 0 PID: 1 Comm: init Not tainted 7.3.8-ouro-linux #1 SMP PREEMPT\n<0>[   12.6] Kernel panic - not syncing: Oops: Fatal exception\n",
        ),
        part(
            "dmesg-efi_pstore-179759038302001",
            1_797_590_383,
            "Oops#1 Part2\n<1>[   12.4] Unable to handle kernel NULL pointer dereference\n",
        ),
    ];
    let crashes = crashes(parts.clone());
    assert_eq!(crashes.len(), 1);
    let crash = &crashes[0];
    assert_eq!(crash.reason, "oops");
    assert_eq!(crash.release.as_deref(), Some("7.3.8-ouro-linux"));
    assert_eq!(crash.build.as_deref(), Some("#1"));
    assert_eq!(
        crash.when,
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_590_384)
    );
    // The oldest first, without the headers.
    assert!(crash.text.starts_with("<1>[   12.4] Unable to handle"));
    assert!(crash.text.ends_with("Fatal exception\n"));
    assert!(!crash.text.contains("Part"));
    assert_eq!(
        crash.files,
        [
            "dmesg-efi_pstore-179759038302001",
            "dmesg-efi_pstore-179759038401001"
        ]
    );
    // The raw bytes, headers and all, in the text's order.
    let raw = [parts[1].bytes.clone(), parts[0].bytes.clone()].concat();
    assert_eq!(crash.sha256, protocol::history::Hash::of(&raw).to_string());
    assert_eq!(crash.reason, "oops");
    assert_eq!(crash.release.as_deref(), Some("7.3.8-ouro-linux"));
    assert_eq!(crash.build.as_deref(), Some("#1"));
    assert!(
        crash
            .text
            .contains("<0>[   12.6] Kernel panic - not syncing: Oops: Fatal exception\n")
    );
}

#[test]
fn dumps_apart_stay_apart() {
    let crashes = crashes(vec![
        part("a", 100, "Panic#1 Part1\nfirst\n"),
        // The same count, a boot later: another dump.
        part("b", 1_000, "Panic#1 Part1\nsecond\n"),
        part("c", 1_001, "Oops#2 Part1\nthird\n"),
        // No header: a dump of its own, its reason unknown.
        part("d", 1_002, "garbled"),
    ]);
    let reasons: Vec<(&str, &str)> = crashes
        .iter()
        .map(|crash| (crash.reason.as_str(), crash.text.as_str()))
        .collect();
    assert_eq!(
        reasons,
        [
            ("panic", "first\n"),
            ("panic", "second\n"),
            ("oops", "third\n"),
            ("unknown", "garbled\n")
        ]
    );
    // A log that names no kernel says none.
    assert_eq!(crashes[0].release, None);
}

#[test]
fn only_the_kernels_log_is_read() {
    let dir = std::env::temp_dir().join(format!("pstore-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("dmesg-efi_pstore-1"), "Panic#1 Part1\nend\n").unwrap();
    std::fs::write(dir.join("console-ramoops-0"), "console\n").unwrap();
    let crashes = read(&dir).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(crashes.len(), 1);
    assert_eq!(crashes[0].files, ["dmesg-efi_pstore-1"]);
}

#[test]
fn only_the_kernels_own_lines_of_a_dump_are_its() {
    assert_eq!(
        kernels("<4>[   12.400113] NVRM: Xid (PCI:000f:01:00): 119, Timeout"),
        Some("NVRM: Xid (PCI:000f:01:00): 119, Timeout")
    );
    assert_eq!(
        kernels("<0>[    0.000000] Booting Linux"),
        Some("Booting Linux")
    );
    // Written by a program: the user facility, 1, whatever level it asked.
    assert_eq!(
        kernels("<12>[   13.1] NVRM: Xid (PCI:000f:01:00): 119, Timeout"),
        None
    );
    assert_eq!(
        kernels("<8>[   13.1] NVRM: a level-0 line of the user facility"),
        None
    );
    // No priority: no knowing whose.
    assert_eq!(kernels("[   13.1] NVRM: Xid"), None);
    assert_eq!(kernels("NVRM: Xid"), None);
    assert_eq!(kernels("<x>[ 1.0] NVRM"), None);
}

#[test]
fn a_dumps_own_lines_are_the_kernels_with_the_dumps_time() {
    let crashes = crashes(vec![part(
        "dmesg-efi_pstore-179759038401001",
        1_797_590_384,
        "Panic#1 Part1\n\
<4>[   12.400113] NVRM: Xid (PCI:000f:01:00): 119, Timeout after 7s of waiting for RPC response from GPU0 GSP!\n\
<12>[   12.500021] NVRM: Xid (PCI:000f:01:00): 119, written by a program\n\
<0>[   12.6] Kernel panic - not syncing: Oops: Fatal exception\n",
    )]);
    let [crash] = &crashes[..] else {
        panic!("{crashes:?}");
    };
    // The time the dump was written, not a line's time since a boot that's
    // gone.
    assert_eq!(
        crash.when,
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_590_384)
    );
    let kernels: Vec<&str> = crash.text.lines().filter_map(kernels).collect();
    assert_eq!(
        kernels,
        [
            "NVRM: Xid (PCI:000f:01:00): 119, Timeout after 7s of waiting for RPC response from GPU0 GSP!",
            "Kernel panic - not syncing: Oops: Fatal exception",
        ]
    );
}
