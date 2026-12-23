// SPDX-License-Identifier: MPL-2.0

//! Against swtpm (`brew install swtpm`): logs made here, measured into a
//! real TPM's PCRs as a machine would, quoted, and verified.

use std::{
    os::unix::net::UnixStream,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

use tpm::{Stream, Tpm};

use super::*;

/// The exporter value of the session the evidence is asked over.
const SESSION: &[u8] = b"session";

struct Swtpm(Child, std::path::PathBuf);

impl Drop for Swtpm {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

fn swtpm(name: &str) -> Option<(Swtpm, Tpm<Stream<UnixStream>>)> {
    let dir = std::env::temp_dir().join(format!("attest-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let child = Command::new("swtpm")
        .args(["socket", "--tpm2", "--flags", "not-need-init,startup-clear"])
        .arg("--tpmstate")
        .arg(format!("dir={}", dir.display()))
        .arg("--server")
        .arg(format!(
            "type=unixio,path={}",
            dir.join("tpm.sock").display()
        ))
        .arg("--ctrl")
        .arg(format!(
            "type=unixio,path={}",
            dir.join("ctrl.sock").display()
        ))
        // It says each client's leaving, which would interleave with the
        // tests' own lines.
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let socket = dir.join("tpm.sock");
    let swtpm = Swtpm(child, dir);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(stream) = UnixStream::connect(&socket) {
            return Some((swtpm, Tpm::new(Stream(stream))));
        }
        assert!(Instant::now() < deadline, "swtpm didn't listen");
        thread::sleep(Duration::from_millis(20));
    }
}

fn sha256(data: &[u8]) -> [u8; 32] {
    digest(&SHA256, data).as_ref().try_into().unwrap()
}

/// A firmware log with one boot application, the UKI, in PCR 4, and a
/// Secure Boot measurement in PCR 7, as the firmware writes it.
fn firmware_log(image: [u8; 32], secure: [u8; 32]) -> Vec<u8> {
    let mut log = Vec::new();
    // The header: PCR 0, EV_NO_ACTION, a SHA-1 slot of zeros, the Spec ID.
    log.extend_from_slice(&0u32.to_le_bytes());
    log.extend_from_slice(&3u32.to_le_bytes());
    log.extend_from_slice(&[0; 20]);
    let mut spec = b"Spec ID Event03\0".to_vec();
    spec.extend_from_slice(&[0; 4 + 4]);
    spec.extend_from_slice(&1u32.to_le_bytes());
    spec.extend_from_slice(&0x000bu16.to_le_bytes());
    spec.extend_from_slice(&32u16.to_le_bytes());
    spec.push(0);
    log.extend_from_slice(&(spec.len() as u32).to_le_bytes());
    log.extend_from_slice(&spec);
    for (pcr, kind, measured) in [(7u32, 0x8000_0001u32, secure), (4, 0x8000_0003, image)] {
        log.extend_from_slice(&pcr.to_le_bytes());
        log.extend_from_slice(&kind.to_le_bytes());
        log.extend_from_slice(&1u32.to_le_bytes());
        log.extend_from_slice(&0x000bu16.to_le_bytes());
        log.extend_from_slice(&measured);
        log.extend_from_slice(&0u32.to_le_bytes());
    }
    log
}

/// An IMA entry for `path`, whose content hashes to `file`, and the value
/// it extends PCR 10 with.
fn ima_entry(path: &str, file: [u8; 32]) -> (Vec<u8>, [u8; 32]) {
    let mut hash = b"sha256:\0".to_vec();
    hash.extend_from_slice(&file);
    let path = format!("{path}\0");
    let mut data = Vec::new();
    data.extend_from_slice(&(hash.len() as u32).to_le_bytes());
    data.extend_from_slice(&hash);
    data.extend_from_slice(&(path.len() as u32).to_le_bytes());
    data.extend_from_slice(path.as_bytes());
    let mut entry = Vec::new();
    entry.extend_from_slice(&10u32.to_le_bytes());
    entry.extend_from_slice(&[1; 20]);
    entry.extend_from_slice(&6u32.to_le_bytes());
    entry.extend_from_slice(b"ima-ng");
    entry.extend_from_slice(&(data.len() as u32).to_le_bytes());
    entry.extend_from_slice(&data);
    (entry, sha256(&data))
}

/// A machine's evidence: its logs measured into the TPM, then quoted.
fn evidence(tpm: &mut Tpm<Stream<UnixStream>>, nonce: &[u8]) -> Evidence {
    let (image, secure) = ([4; 32], [7; 32]);
    tpm.extend(7, &secure).unwrap();
    tpm.extend(4, &image).unwrap();
    let mut ima_log = Vec::new();
    for (path, file) in [
        ("/bin/plugins/network", [1; 32]),
        ("/bin/plugins/time", [2; 32]),
    ] {
        let (entry, measured) = ima_entry(path, file);
        tpm.extend(IMA_PCR, &measured).unwrap();
        ima_log.extend_from_slice(&entry);
    }
    // The history: two changes, into its NV index.
    for change in [[8; 32], [9; 32]] {
        tpm.extend_index(platform::history::INDEX, &change).unwrap();
    }
    Evidence {
        quote: tpm.quote(&qualifying(nonce, SESSION), &PCRS).unwrap(),
        firmware_log: firmware_log(image, secure),
        ima_log,
        history: Some(
            tpm.certify_index(&qualifying(nonce, SESSION), platform::history::INDEX)
                .unwrap(),
        ),
        checkpoint: None,
        shown: None,
    }
}

#[test]
fn a_quote_and_its_logs_verify() {
    let Some((_swtpm, mut tpm)) = swtpm("verify") else {
        return;
    };
    let evidence = evidence(&mut tpm, b"nonce");
    let verified = verify(&evidence, b"nonce", SESSION).unwrap();
    assert_eq!(verified.image, Some([4; 32]));
    assert_eq!(
        verified.programs,
        [
            ("/bin/plugins/network".to_owned(), [1; 32]),
            ("/bin/plugins/time".to_owned(), [2; 32]),
        ]
    );
    assert_eq!(verified.key.len(), 65);
    // The certified index is the two changes replayed from zeros; with one
    // dropped, it isn't.
    assert_eq!(verified.history, Some(replay([0; 32], &[[8; 32], [9; 32]])));
    assert_ne!(verified.history, Some(replay([0; 32], &[[9; 32]])));
    // A certificate for another nonce is refused.
    let mut stale = evidence.clone();
    stale.history = evidence.history.clone().map(|mut c| {
        c.r[0] ^= 1;
        c
    });
    assert!(verify(&stale, b"nonce", SESSION).is_err());
    assert!(!verified.recovered);
    assert!(!verified.locked);

    // Break-glass recovery, used: PCR 11 says so.
    tpm.extend(RECOVERY_PCR, &recovery()).unwrap();
    let evidence = Evidence {
        quote: tpm.quote(&qualifying(b"later", SESSION), &PCRS).unwrap(),
        history: None,
        ..evidence
    };
    assert!(verify(&evidence, b"later", SESSION).unwrap().recovered);

    // The disk keys, locked: the lock PCR says so.
    tpm.extend(tpm::LOCK_PCR, &tpm::LOCKED).unwrap();
    let evidence = Evidence {
        quote: tpm.quote(&qualifying(b"locked", SESSION), &PCRS).unwrap(),
        history: None,
        ..evidence
    };
    let verified = verify(&evidence, b"locked", SESSION).unwrap();
    assert!(verified.recovered && verified.locked);
}

#[test]
fn the_lock_is_what_it_says() {
    assert_eq!(tpm::LOCKED, sha256(b"disk keys locked"));
}

#[test]
fn a_log_read_after_the_quote_verifies_as_far_as_it_goes() {
    let Some((_swtpm, mut tpm)) = swtpm("later") else {
        return;
    };
    let mut evidence = evidence(&mut tpm, b"nonce");
    // A program run between the quote and reading the log.
    let (entry, _) = ima_entry("/bin/plugins/later", [3; 32]);
    evidence.ima_log.extend_from_slice(&entry);
    let verified = verify(&evidence, b"nonce", SESSION).unwrap();
    assert_eq!(verified.programs.len(), 2);
}

#[test]
fn anything_changed_fails() {
    let Some((_swtpm, mut tpm)) = swtpm("tamper") else {
        return;
    };
    let evidence = evidence(&mut tpm, b"nonce");

    let replayed = verify(&evidence, b"another nonce", SESSION).unwrap_err();
    assert!(replayed.contains("another nonce"), "{replayed}");
    // The same nonce over another session: relayed by a node in the middle.
    let relayed = verify(&evidence, b"nonce", b"another session").unwrap_err();
    assert!(relayed.contains("relayed"), "{relayed}");

    let mut changed = evidence.clone();
    let last = changed.ima_log.len() - 3;
    changed.ima_log[last] ^= 1; // a path
    assert!(
        verify(&changed, b"nonce", SESSION)
            .unwrap_err()
            .contains("a log was changed")
    );

    let mut changed = evidence.clone();
    let at = changed.firmware_log.len() - 10;
    changed.firmware_log[at] ^= 1; // the UKI's digest
    assert!(
        verify(&changed, b"nonce", SESSION)
            .unwrap_err()
            .contains("a log was changed")
    );

    let mut changed = evidence;
    changed.quote.attest[40] ^= 1;
    assert!(
        verify(&changed, b"nonce", SESSION)
            .unwrap_err()
            .contains("signature")
    );
}

#[test]
fn a_release_verifies_with_its_key_alone() {
    let dir = std::env::temp_dir().join(format!("release-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let openssl = |args: &str| {
        Command::new("sh")
            .arg("-c")
            .arg(format!("cd {} && {args}", dir.display()))
            .status()
            .is_ok_and(|status| status.success())
    };
    let manifest = "format: release manifest v1\nrelease: dev\nimage:\n  - name: run\n    sha256: "
        .to_owned()
        + &"ab".repeat(32)
        + "\n";
    std::fs::write(dir.join("manifest"), &manifest).unwrap();
    let made = openssl(
        "openssl ecparam -name prime256v1 -genkey -noout -out release.key 2>/dev/null && \
         openssl req -x509 -new -key release.key -subj /CN=release -days 1 -out release.crt 2>/dev/null && \
         openssl dgst -sha256 -sign release.key -out manifest.sig manifest && \
         openssl ecparam -name prime256v1 -genkey -noout -out other.key 2>/dev/null && \
         openssl req -x509 -new -key other.key -subj /CN=other -days 1 -out other.crt 2>/dev/null",
    );
    if !made {
        return; // no openssl here
    }
    let read = |name: &str| std::fs::read(dir.join(name)).unwrap();
    let certificate = String::from_utf8(read("release.crt")).unwrap();
    let signature = read("manifest.sig");
    let verified = verify_release(manifest.as_bytes(), &signature, &certificate).unwrap();
    assert!(verified.names(&[0xab; 32]));

    // Another key's certificate, or a changed manifest, fails.
    let other = String::from_utf8(read("other.crt")).unwrap();
    assert!(verify_release(manifest.as_bytes(), &signature, &other).is_err());
    let changed = manifest.replace("dev", "evil");
    assert!(verify_release(changed.as_bytes(), &signature, &certificate).is_err());
    // One changed byte, even one YAML would read the same, fails: the
    // signature is over the exact bytes, before anything parses them.
    let mut flipped = manifest.clone().into_bytes();
    let last = flipped.len() - 2;
    flipped[last] ^= 1;
    assert!(verify_release(&flipped, &signature, &certificate).is_err());
    let spaced = manifest.replacen("release: dev", "release:  dev", 1);
    assert!(verify_release(spaced.as_bytes(), &signature, &certificate).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn only_programs_the_release_names_are_expected() {
    let manifest = release::Manifest {
        files: vec![release::File {
            path: "/bin/state".to_owned(),
            hash: [1; 32],
        }],
        ..Default::default()
    };
    let ran = vec![
        ("boot_aggregate".to_owned(), [9; 32]),
        // A kernel that starts IMA late names it so.
        ("boot_aggregate_late".to_owned(), [8; 32]),
        ("/bin/state".to_owned(), [1; 32]),
        ("/bin/stranger".to_owned(), [2; 32]),
        ("/bin/state".to_owned(), [3; 32]),
    ];
    assert_eq!(
        super::unexpected(&ran, &manifest),
        vec![
            ("/bin/stranger".to_owned(), [2; 32]),
            ("/bin/state".to_owned(), [3; 32])
        ]
    );
}

#[test]
fn a_vouch_verifies_and_never_passes_for_an_attestation() {
    let Some((_swtpm, mut tpm)) = swtpm("vouch") else {
        return;
    };
    let attestation = evidence(&mut tpm, b"nonce");
    let engram = sha256(b"an engram");
    let vouch = Evidence {
        quote: tpm.quote(&vouching(&engram), &VOUCH_PCRS).unwrap(),
        history: None,
        ..attestation.clone()
    };
    let verified = verify_vouch(&vouch, &engram).unwrap();
    assert_eq!(verified.key.len(), 65);
    assert_eq!(verified.image, Some([4; 32]));
    // For another digest, it isn't.
    assert!(verify_vouch(&vouch, &sha256(b"another")).is_err());
    // It isn't an attestation, whatever nonce it's taken for: its PCRs
    // aren't an attestation's...
    let label = [b"node vouches for ".as_slice(), &engram].concat();
    assert!(verify(&vouch, &label, &[]).is_err());
    // ...and an attestation isn't a vouch, even quoting the vouch's
    // qualifying data.
    let posing = Evidence {
        quote: tpm.quote(&vouching(&engram), &PCRS).unwrap(),
        history: None,
        ..attestation.clone()
    };
    assert!(verify_vouch(&posing, &engram).is_err());
    assert!(verify_vouch(&attestation, &engram).is_err());
}

/// A PCR 7 event measuring the Secure Boot variable `name` holding `data`,
/// as the firmware logs it, and its measurement.
fn variable_event(name: &str, data: &[u8]) -> (Vec<u8>, [u8; 32]) {
    let utf16: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut variable = [0xaau8; 16].to_vec();
    variable.extend_from_slice(&(name.len() as u64).to_le_bytes());
    variable.extend_from_slice(&(data.len() as u64).to_le_bytes());
    variable.extend_from_slice(&utf16);
    variable.extend_from_slice(data);
    let measured = sha256(&variable);
    let mut event = Vec::new();
    event.extend_from_slice(&7u32.to_le_bytes());
    event.extend_from_slice(&0x8000_0001u32.to_le_bytes());
    event.extend_from_slice(&1u32.to_le_bytes());
    event.extend_from_slice(&0x000bu16.to_le_bytes());
    event.extend_from_slice(&measured);
    event.extend_from_slice(&(variable.len() as u32).to_le_bytes());
    event.extend_from_slice(&variable);
    (event, measured)
}

#[test]
fn pcr7_is_predicted_for_a_new_db() {
    // A log with the firmware's header, then SecureBoot, PK, KEK, db.
    let mut log = firmware_log([4; 32], [7; 32]);
    let mut pcr7 = [0u8; 32];
    let extend = |pcr: &mut [u8; 32], m: &[u8; 32]| {
        let both = [pcr.as_slice(), m].concat();
        *pcr = sha256(&both);
    };
    extend(&mut pcr7, &[7; 32]);
    let mut after = pcr7;
    for (name, old, new) in [
        ("PK", b"pk".as_slice(), b"pk".as_slice()),
        ("KEK", b"kek", b"kek"),
        ("db", b"old db", b"new db"),
    ] {
        let (event, measured) = variable_event(name, old);
        log.extend_from_slice(&event);
        extend(&mut pcr7, &measured);
        extend(&mut after, &variable_event(name, new).1);
    }
    // The log replays to today's PCR 7; the prediction is the new db's.
    assert_eq!(predict_pcr7(&log, "db", b"old db"), Some(pcr7));
    assert_eq!(predict_pcr7(&log, "db", b"new db"), Some(after));
    // A variable the log never measured can't be predicted.
    assert_eq!(predict_pcr7(&log, "dbx", b"x"), None);
}

#[test]
fn an_authenticated_write_gives_the_contents_it_sets() {
    let mut auth = vec![0u8; 16]; // EFI_TIME
    let cert = [0x30u8, 0x82, 1, 2];
    auth.extend_from_slice(&((24 + cert.len()) as u32).to_le_bytes());
    auth.extend_from_slice(&[0x00, 0x02, 0xf1, 0x0e]);
    auth.extend_from_slice(&[0x11; 16]); // EFI_CERT_TYPE_PKCS7_GUID
    auth.extend_from_slice(&cert);
    auth.extend_from_slice(b"signature lists");
    assert_eq!(authenticated_contents(&auth), Some(&b"signature lists"[..]));
    assert_eq!(authenticated_contents(&auth[..10]), None);
}
