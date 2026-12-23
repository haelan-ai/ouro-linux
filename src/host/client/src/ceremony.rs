// SPDX-License-Identifier: MPL-2.0

//! `cli organization ceremony`: the key ceremony, as the Key ceremony doc lays it
//! out, on software keys: every key the project and an organization hold,
//! made once in a directory of their own. The real ceremony runs the same
//! steps with each key made inside hardware; here the private keys are
//! files, under `private/`, and nothing in them is secret.
//!
//! The project's: its root, which certifies the release key, which signs
//! each release's manifest. The organization's: its root, which certifies
//! the Secure Boot keys (PK, KEK, db, RSA 2048, which every firmware
//! takes), the node CA, which signs each node's server certificate at
//! install, and the access CA, which signs the certificates of the people
//! who may call a node's API. Every other key is ECDSA P-256.
//!
//! What a ceremony publishes is under `public/`: each certificate, and
//! `fingerprints` (when, with what, each certificate's SHA-256
//! fingerprint), signed by both roots as `fingerprints.project.sig` and
//! `fingerprints.organization.sig`. It checks every chain before it ends. Keys
//! and certificates are made with the AWS-LC cli links, through rcgen,
//! so it needs nothing else on the computer.
//!
//! The roots can be made on a PIV card instead, such as a YubiKey
//! ([`Ceremony::make_project`], [`Ceremony::make_organization`]): each in a slot of its own, where it stays,
//! signing only there, with the card's PIN and a touch. `public/roots`
//! says which card and slot hold each (a line a root, so a set of roots
//! on several cards fits it later), and beside each root's certificate is
//! the card's attestation that the key was made on it
//! (`<root>.attestation.crt`) and the certificate of the card's
//! attestation key, which its maker signed (`<root>.attestation-issuer.crt`).
//! Everything else stays a file, as before.

use std::{
    cell::RefCell,
    fmt, fs,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, PKCS_RSA_SHA256, PublicKeyData, SigningKey,
};

use crate::{piv, sign};

/// A ceremony's outputs, in their directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ceremony {
    pub dir: PathBuf,
    cards: Cards,
}

/// Opens the card with a serial, its PIN proved, for a root it holds.
pub type Open = dyn Fn(u32) -> Result<Box<dyn piv::Card>, String> + Send + Sync;

/// How a ceremony reaches the cards its roots are on: none unless given.
#[derive(Clone, Default)]
struct Cards(Option<Arc<Open>>);

impl fmt::Debug for Cards {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "Cards(given)"
        } else {
            "Cards(none)"
        })
    }
}

impl PartialEq for Cards {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Cards {}

/// The roots, each one's name and what its fingerprints' signature is called.
pub const ROOTS: [(&str, &str); 2] = [
    ("project-root", "project"),
    ("organization-root", "organization"),
];

/// The certificates a project's ceremony makes: its root, and the release
/// key it certifies. An organization keeps them beside its own.
pub const PROJECT: [&str; 2] = ["project-root", "release"];

/// Where a root on a card is: the card's serial and the slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    pub serial: u32,
    pub slot: u8,
}

/// Which part of a ceremony to run: the project's, an organization's
/// (trusting a project's), or both in one folder, as development holds them.
enum Part<'a> {
    Both,
    Project,
    Organization(&'a Ceremony),
}

/// A card, opened once and used by each root on it.
type Shared = Rc<RefCell<Box<dyn piv::Card>>>;

/// A key's private half, wherever it's held: a file, or a key on a card,
/// which signs there.
enum Key {
    File(KeyPair),
    Card {
        card: Shared,
        held: Held,
        /// Its public key, an uncompressed P-256 point.
        public: Vec<u8>,
        /// Why the card last refused, which rcgen's error can't carry.
        why: RefCell<Option<String>>,
    },
}

impl Key {
    /// `err`, from making a certificate with this key, as a person reads it.
    fn failed(&self, err: rcgen::Error) -> String {
        match self {
            Key::Card { why, .. } => why.borrow_mut().take().unwrap_or_else(|| err.to_string()),
            Key::File(_) => err.to_string(),
        }
    }
}

impl PublicKeyData for Key {
    fn der_bytes(&self) -> &[u8] {
        match self {
            Key::File(key) => key.der_bytes(),
            Key::Card { public, .. } => public,
        }
    }

    fn algorithm(&self) -> &'static rcgen::SignatureAlgorithm {
        match self {
            Key::File(key) => key.algorithm(),
            Key::Card { .. } => &PKCS_ECDSA_P256_SHA256,
        }
    }
}

impl SigningKey for Key {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, rcgen::Error> {
        match self {
            Key::File(key) => key.sign(message),
            Key::Card {
                card, held, why, ..
            } => {
                println!(
                    "ceremony: touch YubiKey {} (slot {:02X})",
                    held.serial, held.slot
                );
                piv::sign(
                    &mut **card.borrow_mut(),
                    held.slot,
                    &platform::attest::sha256(message),
                )
                .map_err(|refused| {
                    *why.borrow_mut() = Some(format!(
                        "YubiKey {}, slot {:02X}: {refused}; was it touched while it blinked?",
                        held.serial, held.slot
                    ));
                    rcgen::Error::RemoteKeyError
                })
            }
        }
    }
}

impl Ceremony {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            cards: Cards::default(),
        }
    }

    /// The same ceremony, reaching the cards its roots are on with `open`.
    pub fn with_cards(mut self, open: Arc<Open>) -> Self {
        self.cards = Cards(Some(open));
        self
    }

    /// Where each root on a card is, from `public/roots`: `<root> card
    /// <serial> <slot>` lines. A root not named there is a file.
    pub fn held(&self, root: &str) -> Option<Held> {
        let text = fs::read_to_string(self.dir.join("public/roots")).ok()?;
        // The newest line wins: a ceremony that stopped and ran again
        // made the root again.
        text.lines().rev().find_map(|line| {
            match line.split_whitespace().collect::<Vec<_>>().as_slice() {
                [name, "card", serial, slot] if *name == root => Some(Held {
                    serial: serial.parse().ok()?,
                    slot: u8::from_str_radix(slot, 16).ok()?,
                }),
                _ => None,
            }
        })
    }

    /// The root that certifies the release key: the project's, as nodes
    /// pin it to take a successor without a reinstall.
    pub fn release_root(&self) -> Result<String, String> {
        self.read("project-root")
    }

    /// The key named `name`, to sign with: its file, or the card that holds
    /// it, opened.
    fn signing(&self, name: &str) -> Result<Key, String> {
        self.signing_with(name, &mut Vec::new())
    }

    /// As [`signing`](Self::signing), with the cards `opened` already,
    /// so a card holding both roots is opened, and its PIN asked, once.
    fn signing_with(&self, name: &str, opened: &mut Vec<(u32, Shared)>) -> Result<Key, String> {
        let Some(held) = self.held(name) else {
            return KeyPair::from_pem(&self.private(name)?)
                .map(Key::File)
                .map_err(|err| err.to_string());
        };
        let card = match opened.iter().find(|(serial, _)| *serial == held.serial) {
            Some((_, card)) => card.clone(),
            None => {
                let open = self.cards.0.as_ref().ok_or_else(|| {
                    format!("the {name} is on YubiKey {}: plug it in", held.serial)
                })?;
                let card: Shared = Rc::new(RefCell::new(open(held.serial)?));
                opened.push((held.serial, card.clone()));
                card
            }
        };
        let public = piv::keys(&mut **card.borrow_mut())?
            .into_iter()
            .find(|key| key.slot == held.slot)
            .map(|key| key.public)
            .filter(|public| !public.is_empty())
            .ok_or_else(|| {
                format!(
                    "YubiKey {} holds no P-256 key in slot {:02X}, where its {name} was",
                    held.serial, held.slot
                )
            })?;
        let certificate = platform::release::der(&self.read(name)?)
            .and_then(|der| platform::release::public_key(&der));
        if certificate.as_deref() != Some(public.as_slice()) {
            return Err(format!(
                "slot {:02X} of YubiKey {} holds another key than the {name}'s certificate names",
                held.slot, held.serial
            ));
        }
        Ok(Key::Card {
            card,
            held,
            public,
            why: RefCell::new(None),
        })
    }

    /// Whether the ceremony has run: its fingerprints are there. A
    /// ceremony from before they had that name has them as `record`: they
    /// move to theirs, signatures and all, which still hold.
    pub fn exists(&self) -> bool {
        let older = self.dir.join("public/record");
        if older.exists() && !self.fingerprints().exists() {
            for (from, to) in [
                ("record", "fingerprints"),
                ("record.project.sig", "fingerprints.project.sig"),
                ("record.organization.sig", "fingerprints.organization.sig"),
            ] {
                let _ = fs::rename(
                    self.dir.join("public").join(from),
                    self.dir.join("public").join(to),
                );
            }
        }
        self.fingerprints().exists()
    }

    /// Each certificate's fingerprint, with when and with what the
    /// ceremony ran, which both roots sign.
    pub fn fingerprints(&self) -> PathBuf {
        self.dir.join("public/fingerprints")
    }

    /// A private key, by name, such as `db`.
    pub fn key(&self, name: &str) -> PathBuf {
        self.dir.join("private").join(format!("{name}.key"))
    }

    /// A certificate, by name, such as `db`.
    pub fn certificate(&self, name: &str) -> PathBuf {
        self.dir.join("public").join(format!("{name}.crt"))
    }

    /// A certificate's text, by name.
    pub fn read(&self, name: &str) -> Result<String, String> {
        let path = self.certificate(name);
        fs::read_to_string(&path).map_err(|err| format!("{}: {err}", path.display()))
    }

    /// Runs the ceremony from nothing, in the ceremony's directory, which
    /// must not hold one already: new keys can't boot a disk enrolled with
    /// the old ones. Every key in software, the project's and the
    /// organization's in one folder, as development and its tests hold them,
    /// one person in both parts.
    pub fn make(&self) -> Result<(), String> {
        self.make_with(&Part::Both, None)
    }

    /// The project's ceremony: its root, and the release key it certifies,
    /// which signs each release the project builds. On `card`, the card and
    /// its serial, whose management key and PIN were proved, the root is
    /// made on it.
    pub fn make_project(&self, card: Option<(Box<dyn piv::Card>, u32)>) -> Result<(), String> {
        self.make_with(&Part::Project, card)
    }

    /// An organization's ceremony: its root and the keys it certifies,
    /// trusting `project`'s releases, whose root's and release key's
    /// certificates it keeps beside its own, never a key. On `card`, as in
    /// [`make_project`](Self::make_project), the root is made on it.
    pub fn make_organization(
        &self,
        project: &Ceremony,
        card: Option<(Box<dyn piv::Card>, u32)>,
    ) -> Result<(), String> {
        self.make_with(&Part::Organization(project), card)
    }

    fn make_with(
        &self,
        part: &Part,
        card: Option<(Box<dyn piv::Card>, u32)>,
    ) -> Result<(), String> {
        if self.exists() {
            return Err(format!(
                "{} holds a ceremony already; its keys stay",
                self.dir.display()
            ));
        }
        if let Part::Organization(project) = part {
            // The project's, as it published them: checked before anything
            // is made.
            platform::attest::verify_issued(
                &project.read("release")?,
                &project.read("project-root")?,
            )
            .map_err(|why| {
                format!(
                    "{}'s release key isn't its root's: {why}",
                    project.dir.display()
                )
            })?;
        }
        for dir in ["private", "public"] {
            let dir = self.dir.join(dir);
            fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
        }
        let card = card.map(|(card, serial)| (Rc::new(RefCell::new(card)), serial));
        let mut roots: Vec<(&str, Key)> = Vec::new();

        match part {
            Part::Both | Part::Project => {
                println!("ceremony: the project's root and release key");
                let project = self.root("project-root", "project root", card.as_ref())?;
                self.issue(
                    "release",
                    &project,
                    "release",
                    Kind::Signing,
                    &PKCS_ECDSA_P256_SHA256,
                )?;
                roots.push(("project-root", project.key));
            }
            Part::Organization(project) => {
                println!(
                    "ceremony: trusting the project in {}: its root's and release key's certificates",
                    project.dir.display()
                );
                for name in PROJECT {
                    let path = self.certificate(name);
                    fs::write(&path, project.read(name)?)
                        .map_err(|err| format!("{}: {err}", path.display()))?;
                }
                let path = self.dir.join("public/project");
                fs::write(&path, format!("{}\n", project.dir.display()))
                    .map_err(|err| format!("{}: {err}", path.display()))?;
            }
        }

        if !matches!(part, Part::Project) {
            println!(
                "ceremony: the organization's root, Secure Boot keys, node CA, access CA and config CA"
            );
            let organization =
                self.root("organization-root", "organization root", card.as_ref())?;
            for name in ["PK", "KEK", "db"] {
                self.issue(name, &organization, name, Kind::Signing, &PKCS_RSA_SHA256)?;
            }
            for (name, common) in [
                ("node-ca", "node CA"),
                ("access-ca", "access CA"),
                ("config-ca", "config CA"),
            ] {
                self.issue(
                    name,
                    &organization,
                    common,
                    Kind::Ca,
                    &PKCS_ECDSA_P256_SHA256,
                )?;
            }
            roots.push(("organization-root", organization.key));
        }
        let signing: Vec<(&str, &Key)> = roots.iter().map(|(name, key)| (*name, key)).collect();
        self.write_fingerprints_with(&signing)?;
        if !matches!(part, Part::Project) {
            self.write_enrollment()?;
        }
        println!("ceremony: done; the fingerprints, signed by its roots, are public/fingerprints");
        Ok(())
    }

    /// Whether this ceremony holds `root`'s private half: its file, or a
    /// card it names. An organization holds no project root, only its
    /// certificate.
    fn holds(&self, root: &str) -> bool {
        self.held(root).is_some() || crate::organization::exists(&self.key(root))
    }

    /// Writes every certificate's fingerprint, and signs them with
    /// each root it holds.
    pub(crate) fn write_fingerprints(&self) -> Result<(), String> {
        let mut opened = Vec::new();
        let mut keys = Vec::new();
        for (root, _) in ROOTS {
            if self.holds(root) {
                keys.push((root, self.signing_with(root, &mut opened)?));
            }
        }
        let signing: Vec<(&str, &Key)> = keys.iter().map(|(name, key)| (*name, key)).collect();
        self.write_fingerprints_with(&signing)
    }

    /// The fingerprints, signed with `keys`, each root's it holds, by name.
    fn write_fingerprints_with(&self, keys: &[(&str, &Key)]) -> Result<(), String> {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let held: Vec<(&str, Held)> = ROOTS
            .iter()
            .filter_map(|(root, _)| Some((*root, self.held(root)?)))
            .collect();
        let mut text = match held.is_empty() {
            true => "ceremony: development, software keys\n".to_owned(),
            false => "ceremony: roots made on a card and kept there, working keys in software\n"
                .to_owned(),
        };
        for (root, held) in &held {
            text.push_str(&format!(
                "{root} held: YubiKey {}, slot {:02X}, made there: public/{root}.attestation.crt\n",
                held.serial, held.slot
            ));
        }
        text.push_str(&format!(
            concat!(
                "date: {seconds} seconds since 1970, UTC\ntool: ",
                env!("CLI"),
                " {}, AWS-LC\n"
            ),
            env!("CARGO_PKG_VERSION"),
            seconds = seconds
        ));
        // Those it has: a project's folder has its own two.
        for name in CERTIFICATES
            .into_iter()
            .filter(|name| self.certificate(name).exists())
        {
            let der =
                platform::release::der(&self.read(name)?).ok_or("a certificate is malformed")?;
            let fingerprint: Vec<String> = platform::attest::sha256(&der)
                .iter()
                .map(|byte| format!("{byte:02X}"))
                .collect();
            text.push_str(&format!("{name}: {}\n", fingerprint.join(":")));
        }
        let path = self.fingerprints();
        fs::write(&path, &text).map_err(|err| format!("{}: {err}", path.display()))?;
        // A root that doesn't sign these leaves no signature of older ones.
        for (root, called) in ROOTS {
            if !keys.iter().any(|(name, _)| *name == root) {
                let _ = fs::remove_file(self.dir.join(format!("public/fingerprints.{called}.sig")));
            }
        }
        for (root, key) in keys {
            let called = ROOTS
                .iter()
                .find(|(name, _)| name == root)
                .map(|(_, called)| *called)
                .ok_or_else(|| format!("{root} isn't a root"))?;
            let signature = key.sign(text.as_bytes()).map_err(|err| key.failed(err))?;
            platform::attest::verify_ecdsa(text.as_bytes(), &signature, &self.read(root)?)?;
            let path = self.dir.join(format!("public/fingerprints.{called}.sig"));
            fs::write(&path, signature).map_err(|err| format!("{}: {err}", path.display()))?;
        }
        Ok(())
    }

    /// The db key a rotation makes, `db-next`, signed by the organization
    /// root as db is; made once, kept until it takes db's place.
    pub fn next_db(&self) -> Result<String, String> {
        if !crate::organization::exists(&self.key("db-next")) {
            let key = KeyPair::generate_for(&PKCS_RSA_SHA256).map_err(|err| err.to_string())?;
            let certificate = self.signed(
                "organization-root",
                "organization root",
                params("db", Kind::Signing)?,
                &key,
            )?;
            self.keep("db-next", &key, &certificate)?;
        }
        self.read("db-next")
    }

    /// Makes `db-next` the ceremony's db, once every node holds it: the old
    /// db's key and certificate kept as `db-retired-<when>`, the
    /// fingerprints and enrollment files made again.
    pub fn promote_db(&self, when: u64) -> Result<(), String> {
        let retired = format!("db-retired-{when}");
        for (from, to) in [("db", retired.as_str()), ("db-next", "db")] {
            let key = crate::organization::read(&self.key(from))
                .map_err(|err| format!("{}: {err}", self.key(from).display()))?;
            crate::organization::write(&self.key(to), &key, true)
                .map_err(|err| format!("{}: {err}", self.key(to).display()))?;
            crate::organization::remove(&self.key(from))
                .map_err(|err| format!("{}: {err}", self.key(from).display()))?;
            fs::rename(self.certificate(from), self.certificate(to))
                .map_err(|err| format!("{}: {err}", self.certificate(from).display()))?;
        }
        self.write_fingerprints()?;
        let _ = fs::remove_dir_all(self.enrollment_dir());
        self.write_enrollment()
    }

    /// Where the Secure Boot enrollment files are: `public/enroll`, signed
    /// once, at the ceremony, with PK and KEK.
    fn enrollment_dir(&self) -> PathBuf {
        self.dir.join("public/enroll")
    }

    /// Signs the `.auth` files a machine's firmware enrolls the
    /// organization's db, KEK and PK from, in setup mode, as
    /// `public/enroll/<n>-<name>.auth`, `n` the order to load them, PK last.
    /// Only the ceremony does: it alone holds PK's and KEK's keys.
    fn write_enrollment(&self) -> Result<(), String> {
        let dir = self.enrollment_dir();
        fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
        for (n, (name, file)) in crate::secureboot::auth(self)?.into_iter().enumerate() {
            let path = dir.join(format!("{}-{name}.auth", n + 1));
            fs::write(&path, file).map_err(|err| format!("{}: {err}", path.display()))?;
        }
        Ok(())
    }

    /// The enrollment files the ceremony signed, by file name, in the order
    /// to load them. A ceremony made before they were signed with it signs
    /// them now, once, if its PK and KEK keys are here; otherwise it says
    /// what to do.
    pub fn enrollment(&self) -> Result<Vec<(String, Vec<u8>)>, String> {
        let dir = self.enrollment_dir();
        if !dir.exists() {
            if self.private("PK").is_err() || self.private("KEK").is_err() {
                return Err(format!(
                    "{} has no Secure Boot enrollment files: sign them where the ceremony's PK and KEK keys are",
                    dir.display()
                ));
            }
            self.write_enrollment()?;
        }
        let mut files: Vec<(String, Vec<u8>)> = fs::read_dir(&dir)
            .map_err(|err| format!("{}: {err}", dir.display()))?
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".auth"))
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                fs::read(entry.path())
                    .map(|bytes| (name, bytes))
                    .map_err(|err| format!("{}: {err}", entry.path().display()))
            })
            .collect::<Result<_, _>>()?;
        files.sort();
        if files.len() != 3 {
            return Err(format!(
                "{} should hold db's, KEK's and PK's .auth files",
                dir.display()
            ));
        }
        Ok(files)
    }

    /// A private key's text, by name.
    pub fn private(&self, name: &str) -> Result<String, String> {
        let path = self.key(name);
        crate::organization::read_to_string(&path)
            .map_err(|err| format!("{}: {err}", path.display()))
    }

    /// The config CA: the organization's key for config, P-256, which the
    /// organization root certifies and stamping adds to the anchors, so a
    /// node takes only config a signer it certified signed. Made once:
    /// if the ceremony has it, it stays.
    pub fn config_ca(&self) -> Result<(), String> {
        if self.read("config-ca").is_ok() {
            return Ok(());
        }
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(|err| err.to_string())?;
        let certificate = self.signed(
            "organization-root",
            "organization root",
            params("config CA", Kind::Ca)?,
            &key,
        )?;
        self.keep("config-ca", &key, &certificate)?;
        // A ceremony made before the config CA was one: its fingerprints now name
        // it too, signed again by both roots.
        self.write_fingerprints()
    }

    /// A signer of config, `name`, a person or a tool: a new key, and a
    /// certificate the config CA signs. What `cli apply` signs with.
    pub fn signer(&self, name: &str) -> Result<platform::pki::Credentials, String> {
        self.signer_with(name, &["w"])
    }

    /// A signer of config that may sign only what `permissions` reach (`w`
    /// with a reach, such as `w:network`, and `x` with an intent's kind,
    /// such as `x:boot.Upgrade`, for one an envelope carries), carried in
    /// its certificate as a person's are, which the node holds each signed
    /// apply to.
    pub fn signer_with(
        &self,
        name: &str,
        permissions: &[&str],
    ) -> Result<platform::pki::Credentials, String> {
        if let Some(why) = permissions
            .iter()
            .find_map(|p| platform::pki::valid(p).err())
        {
            return Err(why);
        }
        let (certificate, key) = sign::client_certificate(
            name,
            permissions,
            &self.read("config-ca")?,
            &self.private("config-ca")?,
        )?;
        platform::attest::verify_issued(&certificate, &self.read("config-ca")?)?;
        Ok(platform::pki::Credentials {
            ca: self.read("config-ca")?,
            certificate,
            key,
        })
    }

    /// A node's identity, as installing gives it: a new key, and a
    /// certificate for `platform::pki::SERVER_NAME` the node CA signs, for serving
    /// its API and for calling other nodes' as a client, as nodes of one
    /// cluster do (`serverAuth` and `clientAuth`).
    pub fn node(&self) -> Result<platform::pki::Node, String> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(|err| err.to_string())?;
        let mut params = params(platform::pki::SERVER_NAME, Kind::Signing)?;
        params.subject_alt_names = vec![rcgen::SanType::DnsName(
            platform::pki::SERVER_NAME
                .try_into()
                .map_err(|err: rcgen::Error| err.to_string())?,
        )];
        params.extended_key_usages = vec![
            ExtendedKeyUsagePurpose::ServerAuth,
            ExtendedKeyUsagePurpose::ClientAuth,
        ];
        let certificate = self.signed("node-ca", "node CA", params, &key)?;
        Ok(platform::pki::Node {
            server: certificate,
            server_key: key.serialize_pem(),
        })
    }

    /// Credentials for `name`, a person or a tool, to call a node's API
    /// with `permissions` (letters and a reach, `platform::pki::valid`): a new key, and a client
    /// certificate the access CA signs, with the node CA to know nodes by.
    pub fn client(
        &self,
        name: &str,
        permissions: &[&str],
    ) -> Result<platform::pki::Credentials, String> {
        self.client_of(name, permissions, "access-ca")
    }

    /// Credentials as [`client`](Self::client) makes them, but signed by
    /// the ceremony's CA `issuer`, `access-ca` or `node-ca`: the node CA's
    /// are what a node must refuse.
    pub fn client_of(
        &self,
        name: &str,
        permissions: &[&str],
        issuer: &str,
    ) -> Result<platform::pki::Credentials, String> {
        if !["access-ca", "node-ca"].contains(&issuer) {
            return Err(format!("{issuer} isn't one of the ceremony's CAs"));
        }
        if let Some(why) = permissions
            .iter()
            .find_map(|p| platform::pki::valid(p).err())
        {
            return Err(why);
        }
        let (certificate, key) = sign::client_certificate(
            name,
            permissions,
            &self.read(issuer)?,
            &self.private(issuer)?,
        )?;
        platform::attest::verify_issued(&certificate, &self.read(issuer)?)?;
        Ok(platform::pki::Credentials {
            ca: self.read("node-ca")?,
            certificate,
            key,
        })
    }

    /// `subject` for `key`, signed by the ceremony's CA `issuer`, whose
    /// common name is `common`, in PEM.
    fn signed(
        &self,
        issuer: &str,
        common: &str,
        subject: CertificateParams,
        key: &KeyPair,
    ) -> Result<String, String> {
        let issuer_key = self.signing(issuer)?;
        // The issuer's name is all of it a certificate it signs carries.
        let signer = Issuer::new(params(common, Kind::Ca)?, &issuer_key);
        let certificate = subject
            .signed_by(key, &signer)
            .map_err(|err| issuer_key.failed(err))?;
        platform::attest::verify_issued(&certificate.pem(), &self.read(issuer)?)?;
        Ok(certificate.pem())
    }

    /// Makes a root: a self-signed CA, ECDSA P-256; on `card`, when one is
    /// given, in a slot of its own, with the card's attestation of it.
    fn root(&self, name: &str, common: &str, card: Option<&(Shared, u32)>) -> Result<Made, String> {
        let params = params(common, Kind::Root)?;
        let Some((card, serial)) = card else {
            let key =
                KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(|err| err.to_string())?;
            let certificate = params.self_signed(&key).map_err(|err| err.to_string())?;
            self.keep(name, &key, &certificate.pem())?;
            return Ok(Made {
                name: name.to_owned(),
                params,
                key: Key::File(key),
            });
        };
        let (held, public) = {
            let mut card = card.borrow_mut();
            let slot = piv::empty_slot(&mut **card)?;
            let public = piv::generate(&mut **card, slot)?;
            let attestation = piv::attest(&mut **card, slot)?;
            if platform::release::public_key(&attestation).as_deref() != Some(public.as_slice()) {
                return Err(format!(
                    "YubiKey {serial}'s attestation of slot {slot:02X} names another key than it made"
                ));
            }
            let issuer = piv::attestation_issuer(&mut **card)?;
            for (suffix, der) in [
                ("attestation", &attestation),
                ("attestation-issuer", &issuer),
            ] {
                let path = self.dir.join(format!("public/{name}.{suffix}.crt"));
                fs::write(&path, platform::release::pem("CERTIFICATE", der))
                    .map_err(|err| format!("{}: {err}", path.display()))?;
            }
            (
                Held {
                    serial: *serial,
                    slot,
                },
                public,
            )
        };
        // Said before the root signs anything, so a slot it made is never
        // left unnamed.
        let path = self.dir.join("public/roots");
        let mut roots = fs::read_to_string(&path).unwrap_or_default();
        roots.push_str(&format!("{name} card {} {:02x}\n", held.serial, held.slot));
        fs::write(&path, roots).map_err(|err| format!("{}: {err}", path.display()))?;
        println!(
            "ceremony: the {common}, made on YubiKey {} in slot {:02X}",
            held.serial, held.slot
        );
        let key = Key::Card {
            card: card.clone(),
            held,
            public,
            why: RefCell::new(None),
        };
        let certificate = params.self_signed(&key).map_err(|err| key.failed(err))?;
        let path = self.certificate(name);
        fs::write(&path, certificate.pem()).map_err(|err| format!("{}: {err}", path.display()))?;
        Ok(Made {
            name: name.to_owned(),
            params,
            key,
        })
    }

    /// Makes a key `issuer` certifies.
    fn issue(
        &self,
        name: &str,
        issuer: &Made,
        common: &str,
        kind: Kind,
        algorithm: &'static rcgen::SignatureAlgorithm,
    ) -> Result<(), String> {
        let key = KeyPair::generate_for(algorithm).map_err(|err| err.to_string())?;
        let signer = Issuer::new(issuer.params.clone(), &issuer.key);
        let certificate = params(common, kind)?
            .signed_by(&key, &signer)
            .map_err(|err| issuer.key.failed(err))?;
        self.keep(name, &key, &certificate.pem())?;
        platform::attest::verify_issued(&certificate.pem(), &self.read(&issuer.name)?)
    }

    /// Writes a key, readable by its owner alone, and its certificate.
    fn keep(&self, name: &str, key: &KeyPair, certificate: &str) -> Result<(), String> {
        let path = self.key(name);
        // A key is never written over: new keys can't stand for old ones.
        if crate::organization::exists(&path) {
            return Err(format!("{}: there's a key there already", path.display()));
        }
        crate::organization::write(&path, key.serialize_pem().as_bytes(), true)
            .map_err(|err| format!("{}: {err}", path.display()))?;
        let path = self.certificate(name);
        fs::write(&path, certificate).map_err(|err| format!("{}: {err}", path.display()))
    }
}

/// Every certificate a ceremony makes, in the fingerprints' order.
const CERTIFICATES: [&str; 9] = [
    "project-root",
    "release",
    "organization-root",
    "PK",
    "KEK",
    "db",
    "node-ca",
    "access-ca",
    "config-ca",
];

/// A root made, with what certifying with it takes.
struct Made {
    name: String,
    params: CertificateParams,
    key: Key,
}

/// What a certificate is for.
#[derive(Clone, Copy)]
enum Kind {
    Root,
    Ca,
    Signing,
}

/// A certificate's parameters: `O=development`, `CN=<common>`, and what
/// it may do. Valid from 1975 to 4096, rcgen's default, so a clock that's
/// wrong doesn't matter; rotation is the ceremony's.
fn params(common: &str, kind: Kind) -> Result<CertificateParams, String> {
    let mut params = CertificateParams::new(Vec::new()).map_err(|err| err.to_string())?;
    params
        .distinguished_name
        .push(DnType::OrganizationName, "development");
    params.distinguished_name.push(DnType::CommonName, common);
    let mut serial = [0u8; 16];
    aws_lc_rs::rand::fill(&mut serial).map_err(|err| err.to_string())?;
    serial[0] &= 0x7f;
    params.serial_number = Some(serial.to_vec().into());
    (params.is_ca, params.key_usages) = match kind {
        Kind::Root => (
            IsCa::Ca(BasicConstraints::Unconstrained),
            vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign],
        ),
        Kind::Ca => (
            IsCa::Ca(BasicConstraints::Constrained(0)),
            vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign],
        ),
        Kind::Signing => (IsCa::ExplicitNoCa, vec![KeyUsagePurpose::DigitalSignature]),
    };
    Ok(params)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signer_carries_the_intents_it_may_sign() {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-intent-signer-{}"),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let ceremony = Ceremony::new(&dir);
        ceremony.make().unwrap();
        ceremony.config_ca().unwrap();
        let signer = ceremony
            .signer_with("ops", &["w:network", "x:boot.Upgrade"])
            .unwrap();
        let der = platform::release::der(&signer.certificate).unwrap();
        let held = platform::pki::permissions(&der);
        assert_eq!(held, ["w:network", "x:boot.Upgrade"]);
        assert!(platform::pki::may(
            &held,
            'x',
            "boot.Upgrade.v1.action",
            platform::pki::Class::Intent
        ));
        assert!(!platform::pki::may(
            &held,
            'x',
            "node.Reboot.v1.action",
            platform::pki::Class::Intent
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn credentials_issued_again_hold_what_the_old_held() {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-again-{}"),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let ceremony = Ceremony::new(&dir);
        ceremony.make().unwrap();
        let old = ceremony
            .client("andrew", &["rwx", "r:trust.Recovery"])
            .unwrap();
        let der = platform::release::der(&old.certificate).unwrap();
        let held = platform::pki::permissions(&der);
        let held: Vec<&str> = held.iter().map(String::as_str).collect();
        let new = ceremony.client("andrew", &held).unwrap();
        let again = platform::pki::permissions(&platform::release::der(&new.certificate).unwrap());
        assert_eq!(again, ["rwx", "r:trust.Recovery"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_rotated_db_takes_the_old_ones_place_and_the_old_is_kept() {
        let dir =
            std::env::temp_dir().join(format!(concat!(env!("CLI"), "-db-{}"), std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ceremony = Ceremony::new(&dir);
        ceremony.make().unwrap();
        let old = ceremony.read("db").unwrap();
        let next = ceremony.next_db().unwrap();
        assert_ne!(next, old);
        // Made once: asked again, the same.
        assert_eq!(ceremony.next_db().unwrap(), next);
        platform::attest::verify_issued(&next, &ceremony.read("organization-root").unwrap())
            .unwrap();
        let fingerprints = std::fs::read_to_string(ceremony.fingerprints()).unwrap();
        ceremony.promote_db(42).unwrap();
        assert_eq!(ceremony.read("db").unwrap(), next);
        assert_eq!(ceremony.read("db-retired-42").unwrap(), old);
        assert!(ceremony.private("db-next").is_err());
        assert!(ceremony.private("db-retired-42").is_ok());
        assert_ne!(
            std::fs::read_to_string(ceremony.fingerprints()).unwrap(),
            fingerprints
        );
        assert_eq!(ceremony.enrollment().unwrap().len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_client_certificate_carries_its_name_and_permissions() {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-ceremony-{}"),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let ceremony = Ceremony::new(&dir);
        ceremony.make().unwrap();
        let credentials = ceremony.client("admin", &["r", "x:node.Reboot"]).unwrap();
        let der = platform::release::der(&credentials.certificate).unwrap();
        assert_eq!(platform::pki::name(&der).as_deref(), Some("admin"));
        assert_eq!(platform::pki::permissions(&der), ["r", "x:node.Reboot"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn the_ceremony_signs_the_enrollment_files_and_install_needs_no_secure_boot_key() {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-enroll-{}"),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let ceremony = Ceremony::new(&dir);
        ceremony.make().unwrap();
        let names: Vec<String> = ceremony
            .enrollment()
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names, ["1-db.auth", "2-KEK.auth", "3-PK.auth"]);
        // With PK's and KEK's keys taken away, as an install's computer
        // has them, the files are still there to copy.
        let signed = ceremony.enrollment().unwrap();
        for key in ["PK", "KEK"] {
            std::fs::remove_file(ceremony.key(key)).unwrap();
        }
        assert_eq!(ceremony.enrollment().unwrap(), signed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_node_certificate_serves_and_calls() {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-node-{}"),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let ceremony = Ceremony::new(&dir);
        ceremony.make().unwrap();
        let der = platform::release::der(&ceremony.node().unwrap().server).unwrap();
        // id-kp-serverAuth and id-kp-clientAuth, 1.3.6.1.5.5.7.3.1 and .2.
        let purpose = |last: u8| [0x06, 0x08, 0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, last];
        let has = |oid: [u8; 10]| der.windows(oid.len()).any(|window| window == oid);
        assert!(has(purpose(1)) && has(purpose(2)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_a_signer_signs_verifies_against_the_config_ca() {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-config-{}"),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let ceremony = Ceremony::new(&dir);
        ceremony.make().unwrap();
        ceremony.config_ca().unwrap();
        let ca = ceremony.read("config-ca").unwrap();
        let signer = ceremony.signer("ops").unwrap();
        let documents = b"api:\n  namespace: network\n";
        let signature = crate::sign::ecdsa(&signer.key, documents).unwrap();
        assert_eq!(
            platform::attest::verify_config(documents, &signature, &signer.certificate, &ca)
                .as_deref(),
            Ok("ops")
        );
        // Other documents, or a signer another CA issued, don't verify.
        assert!(
            platform::attest::verify_config(b"other", &signature, &signer.certificate, &ca)
                .is_err()
        );
        let stranger = ceremony.client("ops", &["w"]).unwrap();
        let theirs = crate::sign::ecdsa(&stranger.key, documents).unwrap();
        assert!(
            platform::attest::verify_config(documents, &theirs, &stranger.certificate, &ca)
                .is_err()
        );
        // A signer carries what it may sign, `w` unless it's narrowed.
        let der = |signer: &platform::pki::Credentials| {
            platform::release::der(&signer.certificate).unwrap()
        };
        assert_eq!(platform::pki::signer_permissions(&der(&signer)), ["w"]);
        let network = ceremony.signer_with("net", &["w:network"]).unwrap();
        let signature = crate::sign::ecdsa(&network.key, documents).unwrap();
        assert!(
            platform::attest::verify_config(documents, &signature, &network.certificate, &ca)
                .is_ok()
        );
        let held = platform::pki::signer_permissions(&der(&network));
        assert!(platform::pki::may(
            &held,
            'w',
            "network.Link.v1.configuration",
            platform::pki::Class::Config
        ));
        assert!(!platform::pki::may(
            &held,
            'w',
            "inference.Model.v1.configuration",
            platform::pki::Class::Config
        ));
        assert!(ceremony.signer_with("bad", &["read"]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod release_root {
    use super::*;

    /// A node pinning the project's release root takes a release signed by
    /// any release key the root certified, its certificate beside the
    /// manifest, and refuses one certified by another root.
    #[test]
    fn a_release_key_the_root_certified_signs_releases_without_a_reinstall() {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-release-root-{}"),
            std::process::id()
        ));
        let other = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-release-other-{}"),
            std::process::id()
        ));
        let (_, _) = (fs::remove_dir_all(&dir), fs::remove_dir_all(&other));
        let ceremony = Ceremony::new(&dir);
        ceremony.make().unwrap();
        let elsewhere = Ceremony::new(&other);
        elsewhere.make().unwrap();
        let root = ceremony.read("project-root").unwrap();
        let manifest = platform::release::Manifest {
            release: "next".to_owned(),
            ..Default::default()
        };

        // Signed by the root's release key: taken.
        let (text, signature) = crate::stamp::sign_manifest(&ceremony, &manifest).unwrap();
        let key = ceremony.read("release").unwrap();
        let taken =
            platform::attest::verify_release_rooted(&text, &signature, &key, &root).unwrap();
        assert_eq!(taken.release, "next");
        // The manifest is the same as before release roots, so a node on
        // an older image still reads it.
        assert!(!String::from_utf8_lossy(&text).contains("certificate"));

        // A release key another root certified: refused, though it signed.
        let (text, signature) = crate::stamp::sign_manifest(&elsewhere, &manifest).unwrap();
        let theirs = elsewhere.read("release").unwrap();
        assert!(
            platform::attest::verify_release_rooted(&text, &signature, &theirs, &root).is_err()
        );
        // Nor does the root's certificate pass for another key's signature.
        assert!(platform::attest::verify_release_rooted(&text, &signature, &key, &root).is_err());
        let (_, _) = (fs::remove_dir_all(&dir), fs::remove_dir_all(&other));
    }

    /// `release add` takes only a release a project known here signed, by
    /// the key it carries under that project's root or by its release key.
    #[test]
    fn a_release_is_filed_only_if_a_project_known_here_signed_it() {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-signed-by-{}"),
            std::process::id()
        ));
        let other = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-signed-elsewhere-{}"),
            std::process::id()
        ));
        let (_, _) = (fs::remove_dir_all(&dir), fs::remove_dir_all(&other));
        let ceremony = Ceremony::new(&dir);
        ceremony.make().unwrap();
        let elsewhere = Ceremony::new(&other);
        elsewhere.make().unwrap();
        let manifest = platform::release::Manifest {
            release: "next".to_owned(),
            ..Default::default()
        };
        let (text, signature) = crate::stamp::sign_manifest(&ceremony, &manifest).unwrap();
        let mut signed = platform::release::layout::Release {
            name: "next".to_owned(),
            boot: Vec::new(),
            extensions: Vec::new(),
            manifest: text,
            signature,
            certificate: Some(ceremony.read("release").unwrap().into_bytes()),
            stamp: None,
        };
        let ours = dir.join("public");
        let theirs = other.join("public");

        let known = [theirs.clone(), ours.clone()];
        assert_eq!(
            crate::stamp::signed_by(&signed, &known).unwrap(),
            ours.as_path()
        );
        assert!(crate::stamp::signed_by(&signed, std::slice::from_ref(&theirs)).is_err());
        assert!(crate::stamp::signed_by(&signed, &[]).is_err());
        // Without the key's certificate beside it: the project's release key.
        signed.certificate = None;
        assert!(crate::stamp::signed_by(&signed, std::slice::from_ref(&ours)).is_ok());
        let (_, _) = (fs::remove_dir_all(&dir), fs::remove_dir_all(&other));
    }
}

#[cfg(test)]
mod roots_on_a_card {
    use std::sync::Mutex;

    use aws_lc_rs::{
        digest::{Digest, SHA256},
        signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair},
    };

    use super::*;

    /// A YubiKey in software: its retired slots' keys, an attestation key,
    /// and whether it attests honestly; clones are the same card.
    #[derive(Clone)]
    struct Card(Arc<Mutex<State>>);

    struct State {
        keys: std::collections::BTreeMap<u8, KeyPair>,
        attestation: KeyPair,
        honest: bool,
        signed: usize,
    }

    /// Its value under `tag`, a byte, with a one- or two-byte length.
    fn tlv(tag: u8, value: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        match value.len() {
            n if n < 0x80 => out.push(n as u8),
            n if n < 0x100 => out.extend([0x81, n as u8]),
            n => out.extend([0x82, (n >> 8) as u8, n as u8]),
        }
        out.extend_from_slice(value);
        out
    }

    impl Card {
        fn new(honest: bool) -> Self {
            Card(Arc::new(Mutex::new(State {
                keys: [(
                    0x82,
                    KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap(),
                )]
                .into(),
                attestation: KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap(),
                honest,
                signed: 0,
            })))
        }

        /// Its attestation of `key`'s public half.
        fn attest(state: &State, key: &KeyPair) -> Vec<u8> {
            let issuer = Issuer::new(params("attestation", Kind::Ca).unwrap(), &state.attestation);
            params("attested", Kind::Signing)
                .unwrap()
                .signed_by(key, &issuer)
                .unwrap()
                .der()
                .to_vec()
        }
    }

    impl piv::Card for Card {
        fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
            let mut state = self.0.lock().unwrap();
            let ok = |mut data: Vec<u8>| {
                data.extend([0x90, 0x00]);
                Ok(data)
            };
            match apdu {
                [0x00, 0xf7, 0x00, slot] => match state.keys.get(slot) {
                    Some(key) => ok([
                        tlv(0x01, &[0x11]),
                        tlv(0x02, &[0x02, 0x02]),
                        tlv(0x04, &tlv(0x86, key.public_key_raw())),
                    ]
                    .concat()),
                    // As a YubiKey answers: referenced data not found.
                    None => Ok(vec![0x6a, 0x88]),
                },
                [0x00, 0x47, 0x00, slot, ..] => {
                    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
                    let point = key.public_key_raw().to_vec();
                    state.keys.insert(*slot, key);
                    ok([&[0x7f][..], &tlv(0x49, &tlv(0x86, &point))].concat())
                }
                [0x00, 0x87, 0x11, slot, _, template @ ..] => {
                    let digest = &template[template.len() - 32..];
                    let key = state.keys.get(slot).ok_or("no key")?;
                    let pair = EcdsaKeyPair::from_pkcs8(
                        &ECDSA_P256_SHA256_ASN1_SIGNING,
                        &key.serialize_der(),
                    )
                    .unwrap();
                    let digest = Digest::import_less_safe(digest, &SHA256).unwrap();
                    let signature = pair.sign_digest(&digest).unwrap();
                    state.signed += 1;
                    ok(tlv(0x7c, &tlv(0x82, signature.as_ref())))
                }
                [0x00, 0xf9, slot, 0x00] => {
                    let other = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
                    let key = match state.honest {
                        true => state.keys.get(slot).ok_or("no key")?,
                        false => &other,
                    };
                    ok(Card::attest(&state, key))
                }
                [0x00, 0xcb, 0x3f, 0xff, ..] => {
                    let issuer = params("attestation", Kind::Ca)
                        .unwrap()
                        .self_signed(&state.attestation)
                        .unwrap();
                    ok(tlv(0x53, &tlv(0x70, issuer.der())))
                }
                _ => Ok(vec![0x6d, 0x00]),
            }
        }
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-card-{}-{}"),
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_roots_are_made_on_the_card_and_never_written() {
        let (project_dir, dir) = (folder("project"), folder("made"));
        let card = Card::new(true);
        let project = Ceremony::new(&project_dir);
        project
            .make_project(Some((Box::new(card.clone()), 1_234_567)))
            .unwrap();
        let ceremony = Ceremony::new(&dir);
        ceremony
            .make_organization(&project, Some((Box::new(card.clone()), 1_234_567)))
            .unwrap();

        // Each root in a slot of its own, past the one taken, in its own
        // part's folder; no file.
        assert_eq!(
            project.held("project-root"),
            Some(Held {
                serial: 1_234_567,
                slot: 0x83
            })
        );
        assert_eq!(
            ceremony.held("organization-root"),
            Some(Held {
                serial: 1_234_567,
                slot: 0x84
            })
        );
        assert_eq!(ceremony.held("project-root"), None);
        for (part, root) in [(&project, "project-root"), (&ceremony, "organization-root")] {
            assert!(!crate::organization::exists(&part.key(root)));
            let attestation =
                fs::read_to_string(part.dir.join(format!("public/{root}.attestation.crt")))
                    .unwrap();
            let named =
                platform::release::public_key(&platform::release::der(&attestation).unwrap());
            let certified = platform::release::public_key(
                &platform::release::der(&part.read(root).unwrap()).unwrap(),
            );
            assert_eq!(named, certified);
            assert!(
                part.dir
                    .join(format!("public/{root}.attestation-issuer.crt"))
                    .exists()
            );
        }
        // The organization holds the project's two certificates, never its
        // keys, and nothing of the organization's is in the project's.
        assert_eq!(ceremony.read("release"), project.read("release"));
        assert_eq!(ceremony.read("project-root"), project.read("project-root"));
        assert!(!crate::organization::exists(&ceremony.key("release")));
        assert!(project.private("release").is_ok());
        assert!(project.read("db").is_err());
        assert!(!project_dir.join("public/enroll").exists());
        platform::attest::verify_issued(
            &ceremony.read("release").unwrap(),
            &ceremony.release_root().unwrap(),
        )
        .unwrap();
        for name in ["PK", "KEK", "db", "node-ca", "access-ca", "config-ca"] {
            assert!(ceremony.private(name).is_ok());
            platform::attest::verify_issued(
                &ceremony.read(name).unwrap(),
                &ceremony.read("organization-root").unwrap(),
            )
            .unwrap();
        }
        // Each part's root signs its fingerprints; the organization's name
        // the project's certificates it trusts.
        let text = fs::read_to_string(ceremony.fingerprints()).unwrap();
        assert!(text.contains("organization-root held: YubiKey 1234567, slot 84"));
        assert!(text.contains("project-root: ") && text.contains("release: "));
        let signature = fs::read(dir.join("public/fingerprints.organization.sig")).unwrap();
        platform::attest::verify_ecdsa(
            text.as_bytes(),
            &signature,
            &ceremony.read("organization-root").unwrap(),
        )
        .unwrap();
        assert!(!dir.join("public/fingerprints.project.sig").exists());
        let theirs = fs::read_to_string(project.fingerprints()).unwrap();
        assert!(theirs.contains("project-root held: YubiKey 1234567, slot 83"));
        assert!(!theirs.contains("organization-root"));
        let signature = fs::read(project_dir.join("public/fingerprints.project.sig")).unwrap();
        platform::attest::verify_ecdsa(
            theirs.as_bytes(),
            &signature,
            &project.read("project-root").unwrap(),
        )
        .unwrap();
        // The project: self-signed, the release key, its fingerprints. The
        // organization: self-signed, six working keys, its fingerprints. A
        // touch each.
        assert_eq!(card.0.lock().unwrap().signed, 3 + 8);

        // Later, the organization root signs only with the card at hand.
        assert!(ceremony.next_db().unwrap_err().contains("YubiKey 1234567"));
        let opened = card.clone();
        let ceremony = ceremony.with_cards(Arc::new(move |serial| {
            assert_eq!(serial, 1_234_567);
            Ok(Box::new(opened.clone()) as Box<dyn piv::Card>)
        }));
        let next = ceremony.next_db().unwrap();
        platform::attest::verify_issued(&next, &ceremony.read("organization-root").unwrap())
            .unwrap();
        ceremony.promote_db(7).unwrap();
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&project_dir);
    }

    #[test]
    fn an_organization_trusts_only_a_project_whose_root_certified_its_release_key() {
        let (one, other, dir) = (folder("one"), folder("other"), folder("mixed"));
        let (one, other) = (Ceremony::new(&one), Ceremony::new(&other));
        one.make_project(None).unwrap();
        other.make_project(None).unwrap();
        // A release key from another project beside this one's root.
        fs::copy(other.certificate("release"), one.certificate("release")).unwrap();
        let refused = Ceremony::new(&dir)
            .make_organization(&one, None)
            .unwrap_err();
        assert!(refused.contains("isn't its root's"), "{refused}");
        assert!(!dir.join("public").exists());
        for folder in [&one.dir, &other.dir] {
            let _ = fs::remove_dir_all(folder);
        }
    }

    #[test]
    fn an_attestation_of_another_key_stops_the_ceremony() {
        let dir = folder("dishonest");
        let refused = Ceremony::new(&dir)
            .make_project(Some((Box::new(Card::new(false)), 1)))
            .unwrap_err();
        assert!(refused.contains("names another key"), "{refused}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_card_that_lost_its_root_says_so() {
        let dir = folder("lost");
        let card = Card::new(true);
        let ceremony = Ceremony::new(&dir);
        let project = Ceremony::new(folder("lost-project"));
        project.make_project(None).unwrap();
        ceremony
            .make_organization(&project, Some((Box::new(card.clone()), 9)))
            .unwrap();
        card.0.lock().unwrap().keys.remove(&0x83);
        let opened = card.clone();
        let ceremony = ceremony.with_cards(Arc::new(move |_| {
            Ok(Box::new(opened.clone()) as Box<dyn piv::Card>)
        }));
        let refused = ceremony.next_db().unwrap_err();
        assert!(refused.contains("slot 83"), "{refused}");
        let _ = fs::remove_dir_all(&project.dir);
        let _ = fs::remove_dir_all(&dir);
    }
}
