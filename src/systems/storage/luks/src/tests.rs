// SPDX-License-Identifier: MPL-2.0

//! These need Linux, for the kernel's crypto: `cargo xtask linux-tests`
//! runs them in a container, where `cryptsetup` checks the headers too.

use std::{
    fs::{self, OpenOptions},
    process::Command,
};

use super::*;

/// This run's own tag: its process ID and random bytes, since runs in
/// other containers share the kernel's device mapper and their process IDs
/// start low alike.
fn unique() -> String {
    static TAG: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TAG.get_or_init(|| {
        let mut bytes = [0u8; 4];
        std::io::Read::read_exact(&mut File::open("/dev/urandom").unwrap(), &mut bytes).unwrap();
        let random: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        format!("{}-{random}", std::process::id())
    })
    .clone()
}

fn disk(name: &str) -> (std::path::PathBuf, File) {
    let path = std::env::temp_dir().join(format!("luks-{}-{name}.img", unique()));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .unwrap();
    file.set_len(4 << 20).unwrap();
    (path, file)
}

#[test]
fn base64_round_trips() {
    for bytes in [&b""[..], b"f", b"fo", b"foo", b"foob", &[0xff; 33]] {
        assert_eq!(unbase64(&base64(bytes)).unwrap(), bytes);
    }
    assert_eq!(base64(b"foobar"), "Zm9vYmFy");
}

#[test]
fn pbkdf2_matches_rfc_7914() {
    // RFC 7914, section 11: PBKDF2-HMAC-SHA256, "passwd", "salt", 1 round.
    let key = pbkdf2(b"passwd", b"salt", 1, 64).unwrap();
    assert_eq!(
        key[..16],
        [
            0x55, 0xac, 0x04, 0x6e, 0x56, 0xe3, 0x08, 0x9f, 0xec, 0x16, 0x91, 0xc2, 0x25, 0x44,
            0xb6, 0x05
        ]
    );
}

#[test]
fn a_token_is_kept_in_the_header() {
    let (path, mut file) = disk("token");
    let token = Token {
        kind: "tpm2",
        value: b"sealed bytes",
    };
    format(&mut file, b"the passphrase", Some(&token)).unwrap();
    assert_eq!(
        super::token(&mut file, "tpm2").unwrap().unwrap(),
        b"sealed bytes"
    );
    assert_eq!(super::token(&mut file, "other").unwrap(), None);
    fs::remove_file(path).unwrap();
}

#[test]
fn tokens_are_replaced_and_the_keyslot_still_opens() {
    let (path, mut file) = disk("tokens");
    let token = Token {
        kind: "tpm2",
        value: b"sealed now",
    };
    let volume = format(&mut file, b"the passphrase", Some(&token)).unwrap();
    // Sealed two ways, as across a change of what it's sealed to...
    set_tokens(&mut file, "tpm2", &[b"sealed now", b"sealed next"]).unwrap();
    assert_eq!(
        tokens(&mut file, "tpm2").unwrap(),
        [b"sealed now".to_vec(), b"sealed next".to_vec()]
    );
    // ...then the new way alone.
    set_tokens(&mut file, "tpm2", &[b"sealed next"]).unwrap();
    assert_eq!(
        tokens(&mut file, "tpm2").unwrap(),
        [b"sealed next".to_vec()]
    );
    assert_eq!(
        super::token(&mut file, "tpm2").unwrap().unwrap(),
        b"sealed next"
    );
    let opened = open(&mut file, b"the passphrase").unwrap();
    assert_eq!((opened.key, opened.uuid), (volume.key, volume.uuid));
    fs::remove_file(path).unwrap();
}

#[test]
fn a_formatted_partition_opens_with_its_passphrase_only() {
    let (path, mut file) = disk("open");
    assert!(!is_formatted(&mut &fs::read(&path).unwrap()[..]));
    let made = format(&mut file, b"the passphrase", None).unwrap();
    assert!(is_formatted(&mut &fs::read(&path).unwrap()[..]));

    let opened = open(&mut file, b"the passphrase").unwrap();
    assert_eq!(opened.key, made.key);
    assert_eq!(opened.uuid, made.uuid);
    let wrong = open(&mut file, b"another").err().unwrap();
    assert_eq!(wrong.kind(), io::ErrorKind::PermissionDenied);

    // A damaged first header leaves the second.
    file.seek(SeekFrom::Start(5000)).unwrap();
    file.write_all(b"damage").unwrap();
    assert_eq!(open(&mut file, b"the passphrase").unwrap().key, made.key);
    fs::remove_file(path).unwrap();
}

/// cryptsetup, the reference, reads the header and opens the keyslot with
/// the same passphrase.
#[test]
fn cryptsetup_opens_it_too() {
    if Command::new("cryptsetup")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("no cryptsetup here: not checking against it");
        return;
    }
    let (path, mut file) = disk("cryptsetup");
    format(&mut file, b"the passphrase", None).unwrap();
    // Tokens set afterward, two of them, as a change of what the
    // passphrase is sealed to leaves it: cryptsetup reads the header still.
    set_tokens(&mut file, "tpm2", &[b"sealed now", b"sealed next"]).unwrap();
    let key_file = path.with_extension("key");
    fs::write(&key_file, b"the passphrase").unwrap();

    let dump = Command::new("cryptsetup")
        .arg("luksDump")
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        dump.status.success(),
        "{}",
        String::from_utf8_lossy(&dump.stderr)
    );
    let dumped = String::from_utf8_lossy(&dump.stdout);
    assert!(dumped.contains("1: tpm2"), "{dumped}");
    let test = Command::new("cryptsetup")
        .args(["open", "--test-passphrase", "--key-file"])
        .arg(&key_file)
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        test.status.success(),
        "{}",
        String::from_utf8_lossy(&test.stderr)
    );
    fs::remove_file(path).unwrap();
    fs::remove_file(key_file).unwrap();
}

/// Data written through our own dm-crypt mapping reads back through
/// cryptsetup's, so the two agree on the whole format, the data area too.
#[test]
fn data_written_through_our_mapping_reads_through_cryptsetups() {
    let control = std::path::Path::new("/dev/mapper/control").exists();
    let tools = Command::new("losetup").arg("--version").output().is_ok()
        && Command::new("cryptsetup").arg("--version").output().is_ok();
    if !control || !tools {
        eprintln!("no device mapper or tools here: not mapping");
        return;
    }
    let (path, mut file) = disk("mapped");
    let volume = format(&mut file, b"the passphrase", None).unwrap();
    let loop_device = String::from_utf8(
        Command::new("losetup")
            .args(["--find", "--show"])
            .arg(&path)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned();

    let name = format!("luks-test-{}", unique());
    // One left by a run that failed halfway.
    let _ = platform::syscall::dm::remove(&name);
    let (length, parameters) = volume.target(&loop_device, 4 << 20);
    let (major, minor) = platform::syscall::dm::create(
        &name,
        &[platform::syscall::dm::Target {
            start: 0,
            length,
            kind: "crypt",
            parameters: &parameters,
        }],
    )
    .unwrap();
    let ours = format!("/dev/dm-{minor}");
    // A container's /dev isn't the kernel's: make the node.
    if !std::path::Path::new(&ours).exists() {
        let made = Command::new("mknod")
            .args([&ours, "b", &major.to_string(), &minor.to_string()])
            .status()
            .unwrap();
        assert!(made.success());
    }
    let plain = b"written through our mapping".repeat(100);
    {
        let mut device = OpenOptions::new().write(true).open(&ours).unwrap();
        device.write_all(&plain).unwrap();
        device.sync_all().unwrap();
    }
    platform::syscall::dm::remove(&name).unwrap();

    let key_file = path.with_extension("key");
    fs::write(&key_file, b"the passphrase").unwrap();
    let theirs = format!("{name}-cryptsetup");
    let opened = Command::new("cryptsetup")
        .args(["open", "--key-file"])
        .arg(&key_file)
        .arg(&loop_device)
        .arg(&theirs)
        .status()
        .unwrap();
    assert!(opened.success());
    let read = fs::read(format!("/dev/mapper/{theirs}")).unwrap();
    let _ = Command::new("cryptsetup").args(["close", &theirs]).status();
    let _ = Command::new("losetup")
        .args(["--detach", &loop_device])
        .status();
    assert_eq!(&read[..plain.len()], &plain[..]);

    // And on the partition itself, it's not there in the clear.
    let raw = fs::read(&path).unwrap();
    assert!(!raw.windows(27).any(|w| w == b"written through our mapping"));
    fs::remove_file(path).unwrap();
    fs::remove_file(key_file).unwrap();
}
