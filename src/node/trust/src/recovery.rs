// SPDX-License-Identifier: MPL-2.0

//! Break-glass recovery: a way back in at the node's console when the API
//! can't be reached, such as after network config that cut the node off.
//!
//! The node makes a phrase, 32 letters and digits, and never shows it on
//! the console, the least private place a server has: an admin fetches it
//! once over the API, as the secret `trust.Recovery.v1.secret/default`, which
//! only a fetch with the `recovery` permission takes, writes it down
//! and keeps it offline. Until then it's kept on the encrypted `pki`
//! volume; once fetched, the node keeps no copy, only a TPM object the
//! phrase unlocks, sealed to PCR 7 too, so it works only on this node under
//! Secure Boot, with the TPM's own lockout against guessing:
//!
//! ```text
//! magic    8 bytes   "NODERCV2"
//! used     1 byte    1 while a recovery hasn't been seen by an admin
//! pending  32 bytes  the phrase not yet fetched, or zeros
//! length   2 bytes   big-endian
//! sealed   length bytes, `tpm::Sealed::encode`
//! ```
//!
//! The right phrase, at the console, opens recovery: the console's
//! recovery view, which changes config through the intake and its rules
//! like any client, and nothing more. Its use is measured into PCR 11,
//! which attestation reports, and recorded, so every boot measures it again
//! until an admin fetches the new phrase that replaces it, which is how an
//! admin sees it was used.
//!
//! An admin who fears the written phrase was seen rotates it, on demand: a
//! `trust.Rotation.v1.action` intent (`secret: recovery`), which needs `recovery`,
//! like fetching it. The node makes a new phrase and object at once, so
//! the old phrase opens nothing from then on, and offers the new one to
//! fetch; it isn't a use, so nothing is measured. The answer,
//! `trust.Rotation.v1.result/<id>`, is `phase=done` or `failed` with
//! `reason=`.
//!
//! ```yaml
//! api:
//!   namespace: trust
//!   kind: Rotation
//!   version: v1
//!   facet: action
//! spec:
//!   secret: recovery
//! ```

use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use config::schema::{Described, Nature, Observed, Shape};
use platform::Volume;
use store::{Collection, Key, SOCKET, client::Client};

/// The TPM, which trust holds for every caller.
pub type Tpm = Arc<Mutex<tpm::Tpm<tpm::Device>>>;

/// Where the recovery object is kept on the `pki` volume: past the API's
/// keys, which take at most 64 KiB.
const OFFSET: u64 = 64 << 10;
const MAGIC: &[u8; 8] = b"NODERCV2";
/// The PCRs it's sealed to: the Secure Boot state.
const PCRS: [u32; 1] = [7];
/// The phrase's alphabet: digits and letters but I, L, O and U, which read
/// as others (Crockford's base 32).
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// The phrase's length.
const LENGTH: usize = 32;

pub struct Recovery {
    /// The writer of `trust.Recovery.v1.state` and the phrase.
    store: Mutex<Client>,
    tpm: Tpm,
    /// The version of the phrase on offer, until it's fetched.
    offered: Mutex<Option<u64>>,
    state: Mutex<State>,
}

/// What recovery publishes, `trust.Recovery.v1.state/default`: whether an
/// admin has fetched the phrase, and whether recovery was used and its new
/// phrase not fetched yet. Never the phrase, which waits as the secret
/// `trust.Recovery.v1.secret/default` (`phrase=`, in groups of four) until it's
/// fetched.
const NAMESPACE: &str = "trust";
const PHRASE: &str = "trust.Recovery.v1.secret";
const PHRASE_STATE: &str = "trust.Recovery.v1.state";

/// Recovery's state, described.
const RECOVERY: Described = Described::new(
    PHRASE_STATE,
    "whether the break-glass recovery phrase was fetched, and whether recovery was used since",
    PHRASE_FIELDS,
);

/// The phrase, a secret, described.
const PHRASES: Described = Described::new(
    PHRASE,
    "the break-glass recovery phrase, made this boot, handed out once and then forgotten",
    &[config::schema::Observed {
        name: "phrase",
        shape: config::schema::Shape::Sensitive,
        nature: config::schema::Nature::Fact,
        description: "the phrase, in groups of four",
    }],
);
/// What its state says.
const PHRASE_FIELDS: &[config::schema::Observed] = {
    use config::schema::{Nature::Fact, Observed, Shape};
    const fn field(name: &'static str, description: &'static str) -> Observed {
        Observed {
            name,
            shape: Shape::Text,
            nature: Fact,
            description,
        }
    }
    &[
        field(
            "fetched",
            "true once an admin has fetched the phrase, which the node then forgets",
        ),
        field(
            "used",
            "true once recovery was used at the console and its new phrase isn't fetched yet",
        ),
    ]
};
/// Rotating a secret on demand, kept an hour.
const ROTATION: &str = "trust.Rotation.v1.action";
const ROTATION_LIFETIME: Duration = Duration::from_secs(60 * 60);
static ROTATION_SHAPE: config::schema::Shape =
    config::schema::Shape::Map(&[config::schema::Field {
        name: "secret",
        shape: config::schema::Shape::Choice(&["recovery"]),
        required: true,
        description: "the secret to make again: recovery, the break-glass phrase",
    }]);
/// A rotation's answer, and each field it may hold.
const ROTATED: Described = Described::new_answer(
    "trust.Rotation.v1.result",
    "a rotation asked for: whether the secret was made again",
    &[
        Observed {
            name: "phase",
            shape: Shape::Choice(&["done", "failed"]),
            nature: Nature::Fact,
            description: "done once the secret is made again, or failed",
        },
        Observed {
            name: "reason",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "why it failed",
        },
        Observed {
            name: "requester",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "who asked",
        },
    ],
);

const ROTATION_DESCRIPTION: &str = "makes a secret again at once, so the old one opens nothing, and offers the new one to fetch: recovery, the break-glass phrase, fetched as trust.Recovery.v1.secret";

#[derive(Default)]
struct State {
    /// The `pki` volume, once it's open.
    device: Option<PathBuf>,
    /// Whether PCR 11 has been extended this boot.
    measured: bool,
}

/// What's kept on the volume.
struct Kept {
    used: bool,
    pending: Option<String>,
    sealed: tpm::Sealed,
}

impl Recovery {
    /// Starts recovery with `tpm`, as a client of the store: once the
    /// `pki` volume is open, makes the phrase if there's none, and measures
    /// an unseen use again.
    pub fn start(tpm: Tpm) -> Result<Arc<Self>, String> {
        let connect = || {
            Client::connect_waiting(SOCKET, Duration::from_secs(30))
                .map_err(|err| format!("reaching the store: {err}"))
        };
        let mut store = connect()?;
        store
            .claim_described(
                &[Collection::new(NAMESPACE, PHRASE_STATE)],
                &RECOVERY.published(
                    &[(config::schema::About::Line, "Recovery")],
                    &[
                        ("fetched", config::schema::Mark::Shown, "yes"),
                        ("fetched", config::schema::Mark::Good, "true"),
                        ("fetched", config::schema::Mark::Bad, "false"),
                        ("used", config::schema::Mark::Shown, "yes"),
                        ("used", config::schema::Mark::Bad, "true"),
                    ],
                ),
            )
            .and_then(|()| {
                store.claim_secret_described(
                    &[Collection::new(NAMESPACE, PHRASE)],
                    &PHRASES.published(&[], &[]),
                )
            })
            .map_err(|err| format!("claiming recovery's types: {err}"))?;
        // A fetch takes the phrase: then the node forgets it.
        let mut taken = connect()?
            .watch(&Collection::new(NAMESPACE, PHRASE))
            .map_err(|err| format!("watching the phrase: {err}"))?;
        let recovery = Arc::new(Self {
            store: Mutex::new(store),
            tpm,
            offered: Mutex::new(None),
            state: Mutex::new(State::default()),
        });
        let fetched = Arc::clone(&recovery);
        thread::spawn(move || {
            while let Ok(event) = taken.next_event() {
                if let store::Event::Deleted(_) = event
                    && let Err(err) = fetched.fetched()
                {
                    println!("trust: forgetting the fetched recovery phrase failed: {err}");
                }
            }
        });
        let rotating = Arc::clone(&recovery);
        thread::spawn(move || {
            loop {
                if let Err(err) = rotating.take_rotations() {
                    println!("trust: taking rotations failed: {err}; again in a second");
                }
                thread::sleep(Duration::from_secs(1));
            }
        });
        let starting = Arc::clone(&recovery);
        thread::spawn(move || {
            let device = loop {
                if let Some(device) = starting.volume() {
                    break device;
                }
                thread::sleep(Duration::from_millis(200));
            };
            if let Err(err) = starting.ready(device) {
                println!("trust: break-glass recovery isn't available: {err}");
            }
        });
        Ok(recovery)
    }

    fn store(&self) -> std::sync::MutexGuard<'_, Client> {
        self.store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The `pki` volume's device, once the volume plugin has opened it.
    fn volume(&self) -> Option<PathBuf> {
        let volume = self
            .store()
            .get(&Key::new(Volume::TYPE.0, Volume::TYPE.1, "pki"))
            .ok()
            .flatten()?;
        let volume = Volume::read(&volume.spec)?;
        // Recovery needs the TPM: without one, the volume isn't encrypted.
        volume.encrypted.then(|| PathBuf::from(volume.path))
    }

    /// Publishes what's kept: whether the phrase waits to be fetched, and
    /// whether recovery was used.
    fn publish(&self, fetched: bool, used: bool) {
        let key = Key::new(NAMESPACE, PHRASE_STATE, "default");
        let spec = RECOVERY.write(
            &[
                (config::field!(RECOVERY, "fetched"), fetched.to_string()),
                (config::field!(RECOVERY, "used"), used.to_string()),
            ],
            "kernel",
        );
        let mut store = self.store();
        let _ = match store.get(&key) {
            Ok(None) => store.create(key, spec).map(drop),
            Ok(Some(now)) if now.spec != spec.to_bytes() => {
                store.update(&key, now.version, spec).map(drop)
            }
            _ => Ok(()),
        };
    }

    fn ready(&self, device: PathBuf) -> Result<(), String> {
        let kept = read(&device)?;
        let mut state = self.state.lock().unwrap();
        state.device = Some(device.clone());
        match kept {
            None => {
                replace(&self.tpm, &device, false)?;
                self.publish(false, false);
                self.offer(read(&device)?.and_then(|kept| kept.pending).as_deref());
                println!("trust: made the break-glass recovery phrase; fetch it once over the API");
            }
            Some(kept) if kept.used => {
                measure(&self.tpm, &mut state)?;
                self.publish(kept.pending.is_none(), true);
                self.offer(kept.pending.as_deref());
                println!(
                    "trust: break-glass recovery was used, and its new phrase isn't fetched yet: measured into PCR 11"
                );
            }
            Some(kept) => {
                self.publish(kept.pending.is_none(), false);
                self.offer(kept.pending.as_deref());
            }
        }
        Ok(())
    }

    /// Puts the phrase not yet fetched where a fetch can take it, over
    /// one it replaces.
    fn offer(&self, pending: Option<&str>) {
        let Some(phrase) = pending else { return };
        let key = Key::new(NAMESPACE, PHRASE, "default");
        // A secret's cause is whoever fetches it: it has no source.
        let spec = PHRASES.write_fields(&[(config::field!(PHRASES, "phrase"), groups(phrase))]);
        let mut offered = self.offered.lock().unwrap();
        let mut store = self.store();
        let written = match *offered {
            Some(version) => store
                .update(&key, version, spec.clone())
                .or_else(|_| store.create(key, spec)),
            None => store.create(key, spec),
        };
        *offered = written.ok().map(|record| record.version);
    }

    /// The phrase was fetched: handed over once, so the node keeps no copy,
    /// and a use it stood for has been seen.
    fn fetched(&self) -> Result<(), String> {
        *self.offered.lock().unwrap() = None;
        let state = self.state.lock().unwrap();
        let device = state.device.clone().ok_or("recovery isn't ready yet")?;
        let Some(kept) = read(&device)? else {
            return Ok(());
        };
        if kept.pending.is_none() {
            return Ok(());
        }
        write(
            &device,
            &Kept {
                used: false,
                pending: None,
                sealed: kept.sealed,
            },
        )?;
        self.publish(true, false);
        println!("trust: the break-glass recovery phrase was fetched over the API");
        if kept.used {
            println!(
                "trust: the recovery it replaced is seen: from the next boot, PCR 11 is clear"
            );
        }
        Ok(())
    }
}

impl Recovery {
    /// Takes `trust.Rotation.v1.action` intents, answering each.
    fn take_rotations(&self) -> Result<(), String> {
        fn fail(err: impl std::fmt::Display) -> String {
            err.to_string()
        }
        let mut writer = Client::connect_waiting(SOCKET, Duration::from_secs(30)).map_err(fail)?;
        writer
            .claim_request(
                &Collection::new(NAMESPACE, ROTATION),
                ROTATION_LIFETIME,
                &config::schema::published(&ROTATION_SHAPE, ROTATION_DESCRIPTION),
                ROTATED.r#type(),
            )
            .map_err(fail)?;
        let states = ROTATED.r#type();
        writer
            .claim_described(
                &[Collection::new(NAMESPACE, states)],
                &ROTATED.published(&[], &[]),
            )
            .map_err(fail)?;
        let mut watch = Client::connect(SOCKET)
            .and_then(|c| c.watch(&Collection::new(NAMESPACE, ROTATION)))
            .map_err(fail)?;
        loop {
            let store::Event::Created(intent) = watch.next_event().map_err(fail)? else {
                continue;
            };
            let spec = String::from_utf8_lossy(&intent.spec).into_owned();
            let field = |name: &str| {
                spec.lines()
                    .find_map(|line| line.trim().strip_prefix(&format!("{name}: ")))
                    .map(|value| value.trim().to_owned())
            };
            let requester = field("requester").unwrap_or_else(|| "someone".to_owned());
            let result = match field("secret").as_deref() {
                Some("recovery") => self.rotate(),
                _ => Err("a rotation names its secret: recovery".to_owned()),
            };
            let source = format!("{NAMESPACE}/{ROTATION}/{}", intent.key.id);
            let answer = match &result {
                Ok(()) => ROTATED.write_answer("done", &[], &requester, &source),
                Err(why) => ROTATED.write_failed(why, &requester, &source),
            };
            println!(
                "trust: {requester} asked to rotate the recovery phrase: {}",
                answer.text().replace('\n', ", ")
            );
            let key = Key::new(NAMESPACE, states, &intent.key.id);
            writer.create(key, answer).map_err(fail)?;
        }
    }

    /// Makes the phrase again, as asked: the old one opens nothing now, and
    /// the new one waits to be fetched. A use not yet seen stays recorded,
    /// for the fetch of this phrase to clear.
    fn rotate(&self) -> Result<(), String> {
        let state = self.state.lock().unwrap();
        let device = state.device.clone().ok_or("recovery isn't ready yet")?;
        let used = read(&device)?.is_some_and(|kept| kept.used);
        replace(&self.tpm, &device, used)?;
        self.offer(read(&device)?.and_then(|kept| kept.pending).as_deref());
        self.publish(false, used);
        Ok(())
    }

    /// Checks `phrase`, typed at the console; if it's right, records its
    /// use, measures it and replaces it.
    pub fn recover(&self, phrase: &str) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        let device = state.device.clone().ok_or("recovery isn't ready yet")?;
        let kept = read(&device)?.ok_or("there's no recovery phrase on this node")?;
        let typed: String = phrase
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_uppercase())
            .collect();
        lock(&self.tpm)
            .unseal_with_password(&kept.sealed, &PCRS, typed.as_bytes())
            .map_err(|err| format!("the phrase didn't open recovery: {err}"))?;

        // It was right: measured, recorded, and replaced.
        measure(&self.tpm, &mut state)?;
        replace(&self.tpm, &device, true)?;
        self.offer(read(&device)?.and_then(|kept| kept.pending).as_deref());
        self.publish(false, true);
        println!(
            "trust: break-glass recovery was opened at the console; a new phrase waits to be fetched over the API"
        );
        Ok(())
    }
}

/// A new phrase, sealed in a new object that replaces the kept one, kept
/// to be fetched, with `used` recorded beside it.
fn replace(tpm: &Tpm, device: &PathBuf, used: bool) -> Result<(), String> {
    let mut random = [0u8; LENGTH];
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut random))
        .map_err(|err| err.to_string())?;
    let phrase: String = random
        .iter()
        .map(|byte| ALPHABET[usize::from(byte % 32)] as char)
        .collect();
    let sealed = lock(tpm)
        .seal_with_password(b"recovery", &PCRS, phrase.as_bytes())
        .map_err(|err| err.to_string())?;
    write(
        device,
        &Kept {
            used,
            pending: Some(phrase),
            sealed,
        },
    )
}

/// Extends PCR 11 with recovery's measurement, once a boot.
fn measure(tpm: &Tpm, state: &mut State) -> Result<(), String> {
    if !state.measured {
        lock(tpm)
            .extend(attest::RECOVERY_PCR, &attest::recovery())
            .map_err(|err| err.to_string())?;
        state.measured = true;
    }
    Ok(())
}

/// The phrase in groups of four, as it's written down.
fn groups(phrase: &str) -> String {
    phrase
        .as_bytes()
        .chunks(4)
        .map(|group| String::from_utf8_lossy(group).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

/// What's kept on `device`, if anything.
fn read(device: &PathBuf) -> Result<Option<Kept>, String> {
    let mut file = File::open(device).map_err(|err| err.to_string())?;
    let mut header = [0u8; 8 + 1 + LENGTH + 2];
    file.seek(SeekFrom::Start(OFFSET))
        .and_then(|_| file.read_exact(&mut header))
        .map_err(|err| err.to_string())?;
    if &header[..8] != MAGIC {
        return Ok(None);
    }
    let pending = &header[9..9 + LENGTH];
    let length = usize::from(u16::from_be_bytes([
        header[9 + LENGTH],
        header[10 + LENGTH],
    ]));
    let mut sealed = vec![0; length];
    file.read_exact(&mut sealed)
        .map_err(|err| err.to_string())?;
    Ok(Some(Kept {
        used: header[8] == 1,
        pending: (pending != [0; LENGTH]).then(|| String::from_utf8_lossy(pending).into_owned()),
        sealed: tpm::Sealed::decode(&sealed).ok_or("the kept recovery object is damaged")?,
    }))
}

fn write(device: &PathBuf, kept: &Kept) -> Result<(), String> {
    let encoded = kept.sealed.encode();
    let mut bytes = MAGIC.to_vec();
    bytes.push(u8::from(kept.used));
    let mut pending = [0u8; LENGTH];
    if let Some(phrase) = &kept.pending {
        pending.copy_from_slice(&phrase.as_bytes()[..LENGTH]);
    }
    bytes.extend_from_slice(&pending);
    bytes.extend_from_slice(&(encoded.len() as u16).to_be_bytes());
    bytes.extend_from_slice(&encoded);
    let mut file = OpenOptions::new()
        .write(true)
        .open(device)
        .map_err(|err| err.to_string())?;
    file.seek(SeekFrom::Start(OFFSET))
        .and_then(|_| file.write_all(&bytes))
        .and_then(|()| file.sync_all())
        .map_err(|err| err.to_string())
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
