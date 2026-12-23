// SPDX-License-Identifier: MPL-2.0

//! Against a real TPM 2.0: swtpm (`brew install swtpm`), started for each
//! test on its own state and Unix socket, so no two can meet on a port. Without swtpm the tests say so and
//! pass, except in CI (`CI` set, as CI services set it), where a missing
//! swtpm fails them: a check that didn't run must not pass there.

use std::{
    os::unix::net::UnixStream,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

use super::*;

/// A swtpm of its own, stopped when dropped.
struct Swtpm {
    child: Child,
    dir: std::path::PathBuf,
}

impl Drop for Swtpm {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn swtpm(name: &str) -> Option<(Swtpm, Tpm<Stream<UnixStream>>)> {
    let dir = std::env::temp_dir().join(format!("tpm-{}-{name}", std::process::id()));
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
        .spawn();
    let Ok(child) = child else {
        if std::env::var_os("CI").is_some() {
            panic!("no swtpm on this computer, and CI needs every test to run: install swtpm");
        }
        eprintln!("no swtpm on this computer: not testing against a TPM");
        return None;
    };
    let swtpm = Swtpm { child, dir };
    let deadline = Instant::now() + Duration::from_secs(5);
    let stream = loop {
        match UnixStream::connect(swtpm.dir.join("tpm.sock")) {
            Ok(stream) => break stream,
            Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            Err(err) => panic!("swtpm didn't listen: {err}"),
        }
    };
    Some((swtpm, Tpm::new(Stream(stream))))
}

#[test]
fn a_sealed_secret_unseals_while_the_pcrs_hold() {
    let Some((_swtpm, mut tpm)) = swtpm("unseal") else {
        return;
    };
    let secret = [7u8; 64];
    let sealed = tpm.seal(&secret, &[7]).unwrap();
    assert_eq!(tpm.unseal(&sealed, &[7]).unwrap(), secret);

    // Kept on disk and read back, it still unseals.
    let kept = Sealed::decode(&sealed.encode()).unwrap();
    assert_eq!(tpm.unseal(&kept, &[7]).unwrap(), secret);

    // A PCR it isn't sealed to can change.
    tpm.extend(8, &[1; 32]).unwrap();
    assert_eq!(tpm.unseal(&sealed, &[7]).unwrap(), secret);
}

#[test]
fn a_changed_pcr_refuses_to_unseal() {
    let Some((_swtpm, mut tpm)) = swtpm("refuse") else {
        return;
    };
    let sealed = tpm.seal(b"disk key", &[7]).unwrap();
    // As if the machine booted with Secure Boot set otherwise.
    tpm.extend(7, &[1; 32]).unwrap();
    let err = tpm.unseal(&sealed, &[7]).unwrap_err();
    assert!(
        err.to_string().contains("the PCRs don't match the policy"),
        "{err}"
    );
}

#[test]
fn the_lock_shuts_a_secret_sealed_to_it() {
    let Some((_swtpm, mut tpm)) = swtpm("lock") else {
        return;
    };
    // Sealed to Secure Boot's state as it is, and the lock at zeros.
    let sealed = tpm
        .seal_expecting(b"disk key", &[7], &[(LOCK_PCR, [0; 32])])
        .unwrap();
    assert_eq!(tpm.unseal(&sealed, &[7, LOCK_PCR]).unwrap(), b"disk key");
    // Naming fewer PCRs than it was sealed to doesn't get round the lock.
    assert!(tpm.unseal(&sealed, &[7]).is_err());

    tpm.extend(LOCK_PCR, &LOCKED).unwrap();
    let err = tpm.unseal(&sealed, &[7, LOCK_PCR]).unwrap_err();
    assert!(
        err.to_string().contains("the PCRs don't match the policy"),
        "{err}"
    );
    // Sealed after the lock, to the lock at zeros, it still waits for the
    // next boot.
    let later = tpm
        .seal_expecting(b"disk key", &[7], &[(LOCK_PCR, [0; 32])])
        .unwrap();
    assert!(tpm.unseal(&later, &[7, LOCK_PCR]).is_err());
}

#[test]
fn a_quote_covers_the_pcrs_and_the_nonce() {
    let Some((_swtpm, mut tpm)) = swtpm("quote") else {
        return;
    };
    tpm.extend(4, &[9; 32]).unwrap();
    let values = tpm.pcrs(&[0, 4, 7, 10]).unwrap();
    assert_eq!(values.len(), 4);
    assert_ne!(values[1], [0; 32]);

    let quote = tpm.quote(b"fresh nonce", &[0, 4, 7, 10]).unwrap();
    // TPMS_ATTEST: the TPM's magic, a quote, and the nonce as extra data.
    assert_eq!(quote.attest[..4], 0xff54_4347u32.to_be_bytes());
    assert_eq!(quote.attest[4..6], 0x8018u16.to_be_bytes());
    assert!(quote.attest.windows(11).any(|w| w == b"fresh nonce"));
    assert_eq!((quote.r.len(), quote.s.len()), (32, 32));

    // The same key every time, from the same seed.
    let again = tpm.quote(b"another", &[7]).unwrap();
    assert_eq!(again.key, quote.key);
}

#[test]
fn a_password_sealed_secret_needs_its_password() {
    let Some((_swtpm, mut tpm)) = swtpm("password") else {
        return;
    };
    let sealed = tpm
        .seal_with_password(b"marker", &[7], b"the phrase")
        .unwrap();
    assert_eq!(
        tpm.unseal_with_password(&sealed, &[7], b"the phrase")
            .unwrap(),
        b"marker"
    );
    let wrong = tpm
        .unseal_with_password(&sealed, &[7], b"a guess")
        .unwrap_err();
    assert!(wrong.to_string().contains("wrong password"), "{wrong}");
    // And PCR 7 still has to hold.
    tpm.extend(7, &[1; 32]).unwrap();
    let moved = tpm
        .unseal_with_password(&sealed, &[7], b"the phrase")
        .unwrap_err();
    assert!(
        moved.to_string().contains("don't match the policy"),
        "{moved}"
    );
}

#[test]
fn an_nv_index_extends_from_zeros_and_is_certified() {
    let Some((_swtpm, mut tpm)) = swtpm("index") else {
        return;
    };
    let index = 0x0180_0014;
    tpm.extend_index(index, &[1; 32]).unwrap();
    tpm.extend_index(index, &[2; 32]).unwrap();
    // SHA-256 over the old value and the digest, from zeros, by the TPM's
    // own hash, as a PCR's is.
    let mut expected = [0u8; 32];
    for digest in [[1u8; 32], [2u8; 32]] {
        let mut both = expected.to_vec();
        both.extend_from_slice(&digest);
        expected = tpm.hash(&both).unwrap().try_into().unwrap();
    }
    assert_eq!(tpm.read_index(index).unwrap(), expected);
    let certified = tpm.certify_index(b"nonce", index).unwrap();
    assert!(!certified.attest.is_empty() && !certified.r.is_empty());
}

#[test]
fn the_tpm_says_who_made_it_and_its_firmware() {
    let Some((_swtpm, mut tpm)) = swtpm("identity") else {
        return;
    };
    let (manufacturer, _, firmware) = tpm.identity().unwrap();
    // swtpm reports IBM's ID, as libtpms does.
    assert_eq!(manufacturer, "IBM");
    assert_eq!(firmware.len(), 17);
}

#[test]
fn an_orderly_index_extends_as_an_ordinary_one_does() {
    let Some((_swtpm, mut tpm)) = swtpm("orderly") else {
        return;
    };
    // The same extends, one index orderly and one not, read the same.
    tpm.extend_orderly_index(0x0180_0099, &[1; 32]).unwrap();
    tpm.extend_index(0x0180_0098, &[1; 32]).unwrap();
    assert_eq!(
        tpm.read_index(0x0180_0099).unwrap(),
        tpm.read_index(0x0180_0098).unwrap()
    );
}

/// swtpm on `dir`'s state, kept when it stops: a machine powered off and on.
fn swtpm_on(dir: &std::path::Path) -> Option<(Child, Tpm<Stream<UnixStream>>)> {
    let _ = std::fs::remove_file(dir.join("tpm.sock"));
    let child = Command::new("swtpm")
        .args(["socket", "--tpm2", "--flags", "not-need-init,startup-clear"])
        .arg("--tpmstate")
        .arg(format!("dir={}", dir.display()))
        .arg("--server")
        .arg(format!(
            "type=unixio,path={}",
            dir.join("tpm.sock").display()
        ))
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let stream = loop {
        match UnixStream::connect(dir.join("tpm.sock")) {
            Ok(stream) => break stream,
            Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            Err(err) => panic!("swtpm didn't listen: {err}"),
        }
    };
    Some((child, Tpm::new(Stream(stream))))
}

/// What an orderly index keeps across a reboot: nothing. Every boot starts
/// the TPM with TPM2_Startup(CLEAR), a TPM Reset, after which an orderly
/// extend index reads as never written, even after an orderly TPM2_Shutdown;
/// an ordinary one keeps its value. So the history's proof across reboots is
/// an ordinary index's.
#[test]
fn an_orderly_index_does_not_survive_a_reboot_and_an_ordinary_one_does() {
    let dir = std::env::temp_dir().join(format!("tpm-{}-orderly-cycle", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let Some((mut child, mut tpm)) = swtpm_on(&dir) else {
        return;
    };
    let (orderly, ordinary) = (0x0180_0097, 0x0180_0096);
    tpm.extend_orderly_index(orderly, &[1; 32]).unwrap();
    tpm.extend_index(ordinary, &[1; 32]).unwrap();
    let value = tpm.read_index(ordinary).unwrap();
    // Shut down in order, as the kernel does (TPM2_Shutdown, CLEAR), then off.
    tpm.command(0x145, &[], &[], &0u16.to_be_bytes()).unwrap();
    drop(tpm);
    let _ = child.kill();
    let _ = child.wait();
    let (mut child, mut tpm) = swtpm_on(&dir).unwrap();
    // TPM_RC_NV_UNINITIALIZED.
    assert!(matches!(
        tpm.read_index(orderly),
        Err(Error::Tpm { code: 0x14a, .. })
    ));
    assert_eq!(tpm.read_index(ordinary).ok(), Some(value));
    drop(tpm);
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_index_read_failure_is_never_a_fresh_tpm() {
    struct Failure;
    impl Transport for Failure {
        fn transact(&mut self, _: &[u8]) -> io::Result<Vec<u8>> {
            Err(io::Error::other("unavailable"))
        }
    }
    assert!(Tpm::new(Failure).optional_index(0x0180_0095).is_err());
}

#[test]
fn a_reset_index_starts_again_from_zeros() {
    let Some((_swtpm, mut tpm)) = swtpm("reset") else {
        return;
    };
    tpm.extend_orderly_index(0x0180_0095, &[1; 32]).unwrap();
    let once = tpm.read_index(0x0180_0095).unwrap();
    assert_eq!(tpm.optional_index(0x0180_0095).unwrap(), Some(once));
    tpm.extend_orderly_index(0x0180_0095, &[2; 32]).unwrap();
    tpm.reset_index(0x0180_0095).unwrap();
    assert!(tpm.read_index(0x0180_0095).is_err());
    assert_eq!(tpm.optional_index(0x0180_0095).unwrap(), None);
    tpm.extend_orderly_index(0x0180_0095, &[1; 32]).unwrap();
    assert_eq!(tpm.read_index(0x0180_0095).unwrap(), once);
    // Nothing there: nothing to do.
    tpm.reset_index(0x0180_0094).unwrap();
}

/// An orderly index survives a TPM2_Shutdown(STATE) and the next boot's
/// TPM2_Startup(CLEAR), a TPM Restart, which still starts the PCRs afresh.
#[test]
fn an_orderly_index_survives_a_restart() {
    let dir = std::env::temp_dir().join(format!("tpm-{}-orderly-restart", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let Some((mut child, mut tpm)) = swtpm_on(&dir) else {
        return;
    };
    tpm.extend_orderly_index(0x0180_0097, &[1; 32]).unwrap();
    let value = tpm.read_index(0x0180_0097).unwrap();
    // TPM2_Shutdown(STATE).
    tpm.command(0x145, &[], &[], &1u16.to_be_bytes()).unwrap();
    drop(tpm);
    let _ = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status();
    let _ = child.wait();
    let (mut child, mut tpm) = swtpm_on(&dir).unwrap();
    assert_eq!(tpm.read_index(0x0180_0097).ok(), Some(value));
    drop(tpm);
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}
