// SPDX-License-Identifier: MPL-2.0

//! A TPM 2.0 client: just the commands that seal a secret to PCR values and
//! unseal it again, marshalled by hand from the TCG's TPM 2.0 Library
//! specification, Part 3 (commands) and Part 2 (structures).
//!
//! Sealing makes a data object under the storage key, whose authorization
//! policy is "these PCRs hold the values they hold now" (`TPM2_PolicyPCR`).
//! The TPM gives back the object encrypted under its storage key, which only
//! that TPM can load, and only a session that has passed the same policy
//! can unseal. The storage key itself isn't kept: it's made again from the
//! TPM's owner seed each time, the same key every time for the same
//! template.
//!
//! The transport is `/dev/tpmrm0` on the node ([`Device`]), or any stream
//! that carries raw TPM commands ([`Stream`]), such as swtpm's TCP server,
//! which the host tests use.

use std::{
    fmt,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
};

/// The TPM's record manager on Linux: handles are flushed when the file
/// is closed, so a client that dies leaves nothing loaded.
pub const DEVICE: &str = "/dev/tpmrm0";

/// The PCR the node's boot turns to lock its disk keys. The keys are sealed
/// to it at zeros, its value at power-on; once the disks are open, init
/// extends it with [`LOCKED`], and until the machine restarts nothing can
/// unseal them, as no extend brings a PCR back. None of the firmware's
/// (0–7), IMA's (10) or break-glass recovery's (11).
pub const LOCK_PCR: u32 = 15;

/// What init extends [`LOCK_PCR`] with: SHA-256 of `disk keys locked`.
pub const LOCKED: [u8; 32] = [
    0xf1, 0x2a, 0xbb, 0xec, 0x3b, 0x4a, 0x1b, 0x65, 0x3a, 0x15, 0x1d, 0xfa, 0x0b, 0xda, 0xc8, 0x58,
    0x93, 0x39, 0xc4, 0x38, 0x04, 0xe8, 0x7f, 0xc5, 0x49, 0xd8, 0x5c, 0xbb, 0x5c, 0x91, 0x68, 0x35,
];

// Command codes.
const CREATE_PRIMARY: u32 = 0x131;
const CREATE: u32 = 0x153;
const LOAD: u32 = 0x157;
const UNSEAL: u32 = 0x15e;
const FLUSH_CONTEXT: u32 = 0x165;
const START_AUTH_SESSION: u32 = 0x176;
const PCR_EXTEND: u32 = 0x182;
const POLICY_PCR: u32 = 0x17f;
const POLICY_GET_DIGEST: u32 = 0x189;
const QUOTE: u32 = 0x158;
const POLICY_PASSWORD: u32 = 0x18c;
const HASH: u32 = 0x17d;
const NV_DEFINE_SPACE: u32 = 0x12a;
const NV_UNDEFINE_SPACE: u32 = 0x122;
const NV_EXTEND: u32 = 0x136;
const NV_READ: u32 = 0x14e;
const NV_READ_PUBLIC: u32 = 0x169;
const NV_CERTIFY: u32 = 0x184;
/// TPMA_NV: written and read with the index's own (empty) auth, extended
/// as a PCR is, and not counted toward dictionary-attack lockout.
const NV_AUTHWRITE: u32 = 1 << 2;
const NV_EXTEND_TYPE: u32 = 0x4 << 4;
const NV_AUTHREAD: u32 = 1 << 18;
const NV_NO_DA: u32 = 1 << 25;
/// TPMA_NV_ORDERLY: kept in the TPM's RAM, saved to its flash only on an
/// orderly TPM2_Shutdown, so extending costs the flash nothing.
const NV_ORDERLY: u32 = 1 << 26;

/// TPM_RC_PCR_CHANGED: a PCR moved during a policy session.
const PCR_CHANGED: u32 = 0x128;
/// How many times to try an unseal whose session saw a PCR move.
const UNSEAL_TRIES: usize = 10;
const PCR_READ: u32 = 0x17e;
const GET_CAPABILITY: u32 = 0x17a;
/// TPM_CAP_TPM_PROPERTIES, from TPM_PT_MANUFACTURER (0x105) on: the
/// manufacturer, four words of its vendor string, its type, and its
/// firmware's two words.
const TPM_PROPERTIES: u32 = 6;
const PT_MANUFACTURER: u32 = 0x105;

// Tags, handles and algorithms.
const NO_SESSIONS: u16 = 0x8001;
const SESSIONS: u16 = 0x8002;
const OWNER: u32 = 0x4000_0001;
const NULL: u32 = 0x4000_0007;
const PASSWORD: u32 = 0x4000_0009;
const SHA256: u16 = 0x000b;
const ALG_NULL: u16 = 0x0010;
const AES: u16 = 0x0006;
const CFB: u16 = 0x0043;
const ECC: u16 = 0x0023;
const KEYEDHASH: u16 = 0x0008;
const NIST_P256: u16 = 0x0003;
const ECDSA: u16 = 0x0018;
const POLICY: u8 = 0x01;
const TRIAL: u8 = 0x03;

// Object attributes.
const FIXED_TPM: u32 = 1 << 1;
const FIXED_PARENT: u32 = 1 << 4;
const SENSITIVE_DATA_ORIGIN: u32 = 1 << 5;
const USER_WITH_AUTH: u32 = 1 << 6;
const NO_DA: u32 = 1 << 10;
const RESTRICTED: u32 = 1 << 16;
const DECRYPT: u32 = 1 << 17;
const SIGN: u32 = 1 << 18;

/// Why a TPM call failed.
#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// The TPM refused the command, with this response code, such as a
    /// policy that doesn't hold.
    Tpm {
        command: u32,
        code: u32,
    },
    /// The TPM's answer wasn't what the specification says.
    Malformed,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(err) => write!(f, "{err}"),
            Error::Tpm { command, code } => {
                write!(f, "the TPM refused command {command:#x} with {code:#x}")?;
                // A format-one code, whose low bits are TPM_RC_POLICY_FAIL;
                // the bits between say which session.
                if code & 0x80 != 0 && code & 0x3f == 0x0e {
                    write!(f, ": wrong password")?;
                }
                if *code == 0x921 {
                    write!(
                        f,
                        ": locked out after too many wrong passwords; try again later"
                    )?;
                }
                if code & 0x80 != 0 && code & 0x3f == 0x1d {
                    write!(f, ": the PCRs don't match the policy")?;
                }
                Ok(())
            }
            Error::Malformed => write!(f, "the TPM's answer is malformed"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Error::Io(err)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// How commands reach a TPM.
pub trait Transport {
    /// Sends one command and returns the TPM's whole response.
    fn transact(&mut self, command: &[u8]) -> io::Result<Vec<u8>>;
}

/// The kernel's TPM device: each write is a command, and the next read the
/// whole response.
pub struct Device(File);

impl Transport for Device {
    fn transact(&mut self, command: &[u8]) -> io::Result<Vec<u8>> {
        self.0.write_all(command)?;
        let mut response = vec![0; 4096];
        let len = self.0.read(&mut response)?;
        response.truncate(len);
        Ok(response)
    }
}

/// A stream of raw TPM commands and responses, such as swtpm's server.
pub struct Stream<S>(pub S);

impl<S: Read + Write> Transport for Stream<S> {
    fn transact(&mut self, command: &[u8]) -> io::Result<Vec<u8>> {
        self.0.write_all(command)?;
        let mut header = [0; 10];
        self.0.read_exact(&mut header)?;
        let size = u32::from_be_bytes([header[2], header[3], header[4], header[5]]) as usize;
        let mut response = header.to_vec();
        response.resize(size.max(10), 0);
        self.0.read_exact(&mut response[10..])?;
        Ok(response)
    }
}

/// A secret sealed by a TPM: its encrypted private part and its public
/// part, which together only that TPM can load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sealed {
    pub private: Vec<u8>,
    pub public: Vec<u8>,
}

impl Sealed {
    /// Both parts, each with its length: what to keep on disk.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for part in [&self.private, &self.public] {
            out.extend_from_slice(&(part.len() as u16).to_be_bytes());
            out.extend_from_slice(part);
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut input = Input(bytes);
        let private = input.sized().ok()?.to_vec();
        let public = input.sized().ok()?.to_vec();
        Some(Self { private, public })
    }
}

/// A quote, as the TPM made it: the attestation structure it signed
/// (`TPMS_ATTEST`), the ECDSA signature's two halves, and the attestation
/// key's public area (`TPMT_PUBLIC`), from which a verifier takes the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quote {
    pub attest: Vec<u8>,
    pub r: Vec<u8>,
    pub s: Vec<u8>,
    pub key: Vec<u8>,
}

/// A TPM.
pub struct Tpm<T> {
    transport: T,
}

impl Tpm<Device> {
    /// The node's TPM, through the kernel's record manager.
    pub fn open() -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(DEVICE)?;
        Ok(Self::new(Device(file)))
    }
}

impl<T: Transport> Tpm<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// Seals `secret`, at most 128 bytes, so it unseals only while the
    /// SHA-256 PCRs in `pcrs` hold the values they hold now.
    pub fn seal(&mut self, secret: &[u8], pcrs: &[u32]) -> Result<Sealed> {
        self.seal_with(secret, pcrs, &[], None)
    }

    /// Seals `secret` so it unseals only while the PCRs in `pcrs` hold
    /// what they hold now and each PCR in `expected` holds the value given
    /// with it, whatever it holds now: the policy names values, so a secret
    /// can be sealed to a state the PCRs have left or not reached yet.
    pub fn seal_expecting(
        &mut self,
        secret: &[u8],
        pcrs: &[u32],
        expected: &[(u32, [u8; 32])],
    ) -> Result<Sealed> {
        self.seal_with(secret, pcrs, expected, None)
    }

    /// Seals `secret` so it unseals only while the PCRs in `pcrs` hold
    /// what they hold now, and only with `password`, at most 32 bytes. A
    /// wrong password counts toward the TPM's dictionary-attack lockout,
    /// after which it refuses every try for a while.
    pub fn seal_with_password(
        &mut self,
        secret: &[u8],
        pcrs: &[u32],
        password: &[u8],
    ) -> Result<Sealed> {
        self.seal_with(secret, pcrs, &[], Some(password))
    }

    fn seal_with(
        &mut self,
        secret: &[u8],
        pcrs: &[u32],
        expected: &[(u32, [u8; 32])],
        phrase: Option<&[u8]>,
    ) -> Result<Sealed> {
        let policy = self.policy(pcrs, expected, phrase.is_some())?;
        let parent = self.storage_key()?;

        let mut sensitive = Vec::new();
        put_sized(&mut sensitive, phrase.unwrap_or_default());
        put_sized(&mut sensitive, secret);
        let mut public = Vec::new();
        public.extend_from_slice(&KEYEDHASH.to_be_bytes());
        public.extend_from_slice(&SHA256.to_be_bytes());
        // No userWithAuth: only the policy can open it. With a password,
        // no noDA either: wrong ones count toward the lockout.
        let attributes = if phrase.is_some() {
            FIXED_TPM | FIXED_PARENT
        } else {
            FIXED_TPM | FIXED_PARENT | NO_DA
        };
        public.extend_from_slice(&attributes.to_be_bytes());
        put_sized(&mut public, &policy);
        public.extend_from_slice(&ALG_NULL.to_be_bytes()); // no scheme
        put_sized(&mut public, &[]); // unique

        let mut parameters = Vec::new();
        put_sized(&mut parameters, &sensitive);
        put_sized(&mut parameters, &public);
        put_sized(&mut parameters, &[]); // outsideInfo
        parameters.extend_from_slice(&0u32.to_be_bytes()); // creationPCR

        let response = self.command(CREATE, &[parent], &[password()], &parameters);
        self.flush(parent);
        let response = response?;
        let mut out = after_parameter_size(&response)?;
        let private = out.sized()?.to_vec();
        let public = out.sized()?.to_vec();
        Ok(Sealed { private, public })
    }

    /// The secret `sealed` holds, if the PCRs in `pcrs` hold what they did
    /// when it was sealed.
    pub fn unseal(&mut self, sealed: &Sealed, pcrs: &[u32]) -> Result<Vec<u8>> {
        self.unseal_with(sealed, pcrs, None)
    }

    /// The secret `sealed` holds, sealed with a password, if `password` is
    /// it and the PCRs in `pcrs` hold what they did.
    pub fn unseal_with_password(
        &mut self,
        sealed: &Sealed,
        pcrs: &[u32],
        password: &[u8],
    ) -> Result<Vec<u8>> {
        self.unseal_with(sealed, pcrs, Some(password))
    }

    fn unseal_with(
        &mut self,
        sealed: &Sealed,
        pcrs: &[u32],
        phrase: Option<&[u8]>,
    ) -> Result<Vec<u8>> {
        let parent = self.storage_key()?;
        let mut parameters = Vec::new();
        put_sized(&mut parameters, &sealed.private);
        put_sized(&mut parameters, &sealed.public);
        let loaded = self.command(LOAD, &[parent], &[password()], &parameters);
        self.flush(parent);
        let object = Input(&loaded?[10..]).u32()?;

        // A policy session remembers which PCR values it saw; any PCR
        // extended before the unseal, as IMA does with each program that
        // runs, makes the TPM refuse with TPM_RC_PCR_CHANGED, though the
        // PCRs sealed to still hold. Then it's tried again, with a new
        // session.
        let mut unsealed = Err(Error::Malformed);
        for _ in 0..UNSEAL_TRIES {
            unsealed = self.policy_session(POLICY).and_then(|session| {
                let passed = self.policy_pcr(session, pcrs).and_then(|()| {
                    if phrase.is_some() {
                        self.command(POLICY_PASSWORD, &[session], &[], &[])?;
                    }
                    let entry = auth_with(session, phrase.unwrap_or_default());
                    let response = self.command(UNSEAL, &[object], &[entry], &[])?;
                    Ok(after_parameter_size(&response)?.sized()?.to_vec())
                });
                self.flush(session);
                passed
            });
            if !matches!(
                unsealed,
                Err(Error::Tpm {
                    code: PCR_CHANGED,
                    ..
                })
            ) {
                break;
            }
        }
        self.flush(object);
        unsealed
    }

    /// The SHA-256 PCRs `pcrs`, in the order asked.
    pub fn pcrs(&mut self, pcrs: &[u32]) -> Result<Vec<[u8; 32]>> {
        // The TPM answers at most eight digests at a time.
        let mut values = Vec::new();
        for chunk in pcrs.chunks(8) {
            let response = self.command(PCR_READ, &[], &[], &selection(chunk))?;
            let mut input = Input(&response[10..]);
            input.u32()?; // update counter
            input.take(4 + 2 + 1 + 3)?; // the selection read
            let count = input.u32()?;
            if count as usize != chunk.len() {
                return Err(Error::Malformed);
            }
            for _ in 0..count {
                values.push(input.sized()?.try_into().map_err(|_| Error::Malformed)?);
            }
        }
        Ok(values)
    }

    /// A quote: the TPM's signature, with its attestation key, over the
    /// SHA-256 PCRs `pcrs` and `nonce`, which the verifier chose so an old
    /// quote can't be replayed.
    pub fn quote(&mut self, nonce: &[u8], pcrs: &[u32]) -> Result<Quote> {
        let (key, public) = self.attestation_key()?;
        let mut parameters = Vec::new();
        put_sized(&mut parameters, nonce);
        parameters.extend_from_slice(&ALG_NULL.to_be_bytes()); // the key's own scheme
        parameters.extend_from_slice(&selection(pcrs));
        let response = self.command(QUOTE, &[key], &[password()], &parameters);
        self.flush(key);
        let response = response?;
        let mut out = after_parameter_size(&response)?;
        let attest = out.sized()?.to_vec();
        let mut signature = Input(out.0);
        signature.take(4)?; // ECDSA, SHA-256
        let r = signature.sized()?.to_vec();
        let s = signature.sized()?.to_vec();
        Ok(Quote {
            attest,
            r,
            s,
            key: public,
        })
    }

    /// The attestation key: an ECC P-256 key that signs only what the TPM
    /// itself makes, such as quotes, under the owner hierarchy, the same
    /// one each time. Returns its handle and its public area.
    fn attestation_key(&mut self) -> Result<(u32, Vec<u8>)> {
        let mut sensitive = Vec::new();
        put_sized(&mut sensitive, &[]);
        put_sized(&mut sensitive, &[]);
        let mut public = Vec::new();
        public.extend_from_slice(&ECC.to_be_bytes());
        public.extend_from_slice(&SHA256.to_be_bytes());
        let attributes = FIXED_TPM
            | FIXED_PARENT
            | SENSITIVE_DATA_ORIGIN
            | USER_WITH_AUTH
            | NO_DA
            | RESTRICTED
            | SIGN;
        public.extend_from_slice(&attributes.to_be_bytes());
        put_sized(&mut public, &[]); // no policy
        for field in [ALG_NULL, ECDSA, SHA256, NIST_P256, ALG_NULL] {
            public.extend_from_slice(&field.to_be_bytes());
        }
        put_sized(&mut public, &[]); // x
        put_sized(&mut public, &[]); // y

        let mut parameters = Vec::new();
        put_sized(&mut parameters, &sensitive);
        put_sized(&mut parameters, &public);
        put_sized(&mut parameters, &[]);
        parameters.extend_from_slice(&0u32.to_be_bytes());
        let response = self.command(CREATE_PRIMARY, &[OWNER], &[password()], &parameters)?;
        let mut input = Input(&response[10..]);
        let handle = input.u32()?;
        input.u32()?; // parameter size
        let public = input.sized()?.to_vec();
        Ok((handle, public))
    }

    /// SHA-256 of `data`, at most 1024 bytes, which the TPM works out, so
    /// this library needs no hashing of its own.
    fn hash(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        let mut parameters = Vec::new();
        put_sized(&mut parameters, data);
        parameters.extend_from_slice(&SHA256.to_be_bytes());
        parameters.extend_from_slice(&NULL.to_be_bytes()); // no ticket
        let response = self.command(HASH, &[], &[], &parameters)?;
        Ok(Input(&response[10..]).sized()?.to_vec())
    }

    /// Extends the NV index `index`, an extend-only register in the TPM's
    /// non-volatile memory, which a reboot doesn't reset, with `digest`,
    /// defining it first if it isn't there. Its value is SHA-256 over its
    /// old value and `digest`, from zeros, as a PCR's is.
    pub fn extend_index(&mut self, index: u32, digest: &[u8; 32]) -> Result<()> {
        self.extend_index_as(index, digest, false)
    }

    /// As [`Tpm::extend_index`], for an index defined orderly
    /// (`TPMA_NV_ORDERLY`): each extend changes the TPM's RAM alone, and
    /// the value reaches its flash on an orderly TPM2_Shutdown, which the
    /// kernel sends as the system goes down. After a power cut it starts
    /// from the value last saved.
    pub fn extend_orderly_index(&mut self, index: u32, digest: &[u8; 32]) -> Result<()> {
        self.extend_index_as(index, digest, true)
    }

    fn extend_index_as(&mut self, index: u32, digest: &[u8; 32], orderly: bool) -> Result<()> {
        if self.command(NV_READ_PUBLIC, &[index], &[], &[]).is_err() {
            let mut public = Vec::new();
            public.extend_from_slice(&index.to_be_bytes());
            public.extend_from_slice(&SHA256.to_be_bytes());
            let attributes = NV_AUTHWRITE
                | NV_EXTEND_TYPE
                | NV_AUTHREAD
                | NV_NO_DA
                | if orderly { NV_ORDERLY } else { 0 };
            public.extend_from_slice(&attributes.to_be_bytes());
            put_sized(&mut public, &[]); // no policy
            public.extend_from_slice(&32u16.to_be_bytes());
            let mut parameters = Vec::new();
            put_sized(&mut parameters, &[]); // no auth
            put_sized(&mut parameters, &public);
            self.command(NV_DEFINE_SPACE, &[OWNER], &[password()], &parameters)?;
        }
        let mut parameters = Vec::new();
        put_sized(&mut parameters, digest);
        self.command(NV_EXTEND, &[index, index], &[password()], &parameters)
            .map(drop)
    }

    /// Starts the NV index `index` again from zeros: undefined, if it's
    /// there, so its next extend defines it anew. For an orderly index,
    /// whose value a reboot doesn't keep, so it means the same every boot.
    pub fn reset_index(&mut self, index: u32) -> Result<()> {
        if self.command(NV_READ_PUBLIC, &[index], &[], &[]).is_ok() {
            self.command(NV_UNDEFINE_SPACE, &[OWNER, index], &[password()], &[])?;
        }
        Ok(())
    }

    /// An undefined handle or an index awaiting its first write has no
    /// value. An I/O, authorization or decoding failure proves no such thing.
    pub fn optional_index(&mut self, index: u32) -> Result<Option<[u8; 32]>> {
        match self.read_index(index) {
            Ok(value) => Ok(Some(value)),
            Err(Error::Tpm {
                command: NV_READ,
                // TPM_RC_HANDLE for either NV_Read handle, or TPM_RC_NV_UNINITIALIZED.
                code: 0x18b | 0x28b | 0x14a,
            }) => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// The NV index `index`'s value, once it has been extended.
    pub fn read_index(&mut self, index: u32) -> Result<[u8; 32]> {
        let mut parameters = 32u16.to_be_bytes().to_vec();
        parameters.extend_from_slice(&0u16.to_be_bytes());
        let response = self.command(NV_READ, &[index, index], &[password()], &parameters)?;
        after_parameter_size(&response)?
            .sized()?
            .try_into()
            .map_err(|_| Error::Malformed)
    }

    /// Who made the TPM and what firmware it runs, as it says itself
    /// (`TPM2_GetCapability`): its manufacturer's four-letter ID, its
    /// vendor string, and its firmware version as two words, in hex.
    pub fn identity(&mut self) -> Result<(String, String, String)> {
        let mut parameters = TPM_PROPERTIES.to_be_bytes().to_vec();
        parameters.extend_from_slice(&PT_MANUFACTURER.to_be_bytes());
        parameters.extend_from_slice(&8u32.to_be_bytes());
        let response = self.command(GET_CAPABILITY, &[], &[], &parameters)?;
        let mut input = Input(response.get(10..).ok_or(Error::Malformed)?);
        input.take(1)?; // more data
        input.u32()?; // the capability
        let mut properties = std::collections::BTreeMap::new();
        for _ in 0..input.u32()? {
            let property = input.u32()?;
            properties.insert(property, input.u32()?);
        }
        let text = |words: &[u32]| -> String {
            words
                .iter()
                .flat_map(|word| word.to_be_bytes())
                .filter(|byte| byte.is_ascii_graphic() || *byte == b' ')
                .map(char::from)
                .collect::<String>()
                .trim()
                .to_owned()
        };
        let get = |property: u32| properties.get(&property).copied().unwrap_or(0);
        let manufacturer = text(&[get(0x105)]);
        let vendor = text(&[get(0x106), get(0x107), get(0x108), get(0x109)]);
        let firmware = format!("{:08x}.{:08x}", get(0x10b), get(0x10c));
        Ok((manufacturer, vendor, firmware))
    }

    /// The TPM's signature, with its attestation key, over the NV index
    /// `index`'s value and `nonce`: as a quote is to PCRs, a certificate is
    /// to an NV index.
    pub fn certify_index(&mut self, nonce: &[u8], index: u32) -> Result<Quote> {
        let (key, public) = self.attestation_key()?;
        let mut parameters = Vec::new();
        put_sized(&mut parameters, nonce);
        parameters.extend_from_slice(&ALG_NULL.to_be_bytes()); // the key's own scheme
        parameters.extend_from_slice(&32u16.to_be_bytes());
        parameters.extend_from_slice(&0u16.to_be_bytes());
        let response = self.command(
            NV_CERTIFY,
            &[key, index, index],
            &[password(), password()],
            &parameters,
        );
        self.flush(key);
        let response = response?;
        let mut out = after_parameter_size(&response)?;
        let attest = out.sized()?.to_vec();
        let mut signature = Input(out.0);
        signature.take(4)?; // ECDSA, SHA-256
        let r = signature.sized()?.to_vec();
        let s = signature.sized()?.to_vec();
        Ok(Quote {
            attest,
            r,
            s,
            key: public,
        })
    }

    /// Extends PCR `index` with a SHA-256 `digest`, as a measurement does.
    pub fn extend(&mut self, index: u32, digest: &[u8; 32]) -> Result<()> {
        let mut parameters = Vec::new();
        parameters.extend_from_slice(&1u32.to_be_bytes());
        parameters.extend_from_slice(&SHA256.to_be_bytes());
        parameters.extend_from_slice(digest);
        self.command(PCR_EXTEND, &[index], &[password()], &parameters)
            .map(drop)
    }

    /// The policy digest of "the PCRs in `pcrs` hold what they hold now,
    /// and those in `expected` the values given", from a trial session.
    fn policy(
        &mut self,
        pcrs: &[u32],
        expected: &[(u32, [u8; 32])],
        password: bool,
    ) -> Result<Vec<u8>> {
        let values = if expected.is_empty() {
            // The TPM's own values.
            Vec::new()
        } else {
            // Every PCR's value, in the selection's order, lowest first.
            let mut all: Vec<(u32, [u8; 32])> = expected.to_vec();
            for (pcr, value) in pcrs.iter().zip(self.pcrs(pcrs)?) {
                all.push((*pcr, value));
            }
            all.sort_by_key(|(pcr, _)| *pcr);
            let joined: Vec<u8> = all.iter().flat_map(|(_, value)| *value).collect();
            self.hash(&joined)?
        };
        let mut selected: Vec<u32> = pcrs.to_vec();
        selected.extend(expected.iter().map(|(pcr, _)| *pcr));
        let session = self.policy_session(TRIAL)?;
        let digest = self
            .policy_pcr_with(session, &selected, &values)
            .and_then(|()| {
                if password {
                    self.command(POLICY_PASSWORD, &[session], &[], &[])?;
                }
                let response = self.command(POLICY_GET_DIGEST, &[session], &[], &[])?;
                Ok(Input(&response[10..]).sized()?.to_vec())
            });
        self.flush(session);
        digest
    }

    fn policy_session(&mut self, kind: u8) -> Result<u32> {
        let mut parameters = Vec::new();
        put_sized(&mut parameters, &[0x5a; 16]); // nonceCaller
        put_sized(&mut parameters, &[]); // encryptedSalt
        parameters.push(kind);
        parameters.extend_from_slice(&ALG_NULL.to_be_bytes()); // no parameter encryption
        parameters.extend_from_slice(&SHA256.to_be_bytes());
        let response = self.command(START_AUTH_SESSION, &[NULL, NULL], &[], &parameters)?;
        Input(&response[10..]).u32()
    }

    fn policy_pcr(&mut self, session: u32, pcrs: &[u32]) -> Result<()> {
        // An empty digest: the TPM's own values.
        self.policy_pcr_with(session, pcrs, &[])
    }

    fn policy_pcr_with(&mut self, session: u32, pcrs: &[u32], digest: &[u8]) -> Result<()> {
        let mut parameters = Vec::new();
        put_sized(&mut parameters, digest);
        parameters.extend_from_slice(&selection(pcrs));
        self.command(POLICY_PCR, &[session], &[], &parameters)
            .map(drop)
    }

    /// The storage key: an ECC P-256 decryption key under the owner
    /// hierarchy, the same one each time for this template.
    fn storage_key(&mut self) -> Result<u32> {
        let mut sensitive = Vec::new();
        put_sized(&mut sensitive, &[]);
        put_sized(&mut sensitive, &[]);
        let mut public = Vec::new();
        public.extend_from_slice(&ECC.to_be_bytes());
        public.extend_from_slice(&SHA256.to_be_bytes());
        let attributes = FIXED_TPM
            | FIXED_PARENT
            | SENSITIVE_DATA_ORIGIN
            | USER_WITH_AUTH
            | NO_DA
            | RESTRICTED
            | DECRYPT;
        public.extend_from_slice(&attributes.to_be_bytes());
        put_sized(&mut public, &[]); // no policy
        for field in [AES, 128, CFB, ALG_NULL, NIST_P256, ALG_NULL] {
            public.extend_from_slice(&field.to_be_bytes());
        }
        put_sized(&mut public, &[]); // x
        put_sized(&mut public, &[]); // y

        let mut parameters = Vec::new();
        put_sized(&mut parameters, &sensitive);
        put_sized(&mut parameters, &public);
        put_sized(&mut parameters, &[]); // outsideInfo
        parameters.extend_from_slice(&0u32.to_be_bytes()); // creationPCR
        let response = self.command(CREATE_PRIMARY, &[OWNER], &[password()], &parameters)?;
        Input(&response[10..]).u32()
    }

    fn flush(&mut self, handle: u32) {
        let _ = self.command(FLUSH_CONTEXT, &[], &[], &handle.to_be_bytes());
    }

    /// Sends a command, with `sessions` authorizing its handles in order,
    /// and returns the whole response, checked for success.
    fn command(
        &mut self,
        code: u32,
        handles: &[u32],
        sessions: &[Vec<u8>],
        parameters: &[u8],
    ) -> Result<Vec<u8>> {
        // FlushContext's handle is a parameter, not an authorized handle.
        let mut body = Vec::new();
        for handle in handles {
            body.extend_from_slice(&handle.to_be_bytes());
        }
        if !sessions.is_empty() {
            let area: Vec<u8> = sessions.concat();
            body.extend_from_slice(&(area.len() as u32).to_be_bytes());
            body.extend_from_slice(&area);
        }
        body.extend_from_slice(parameters);

        let tag = if sessions.is_empty() {
            NO_SESSIONS
        } else {
            SESSIONS
        };
        let mut command = Vec::with_capacity(10 + body.len());
        command.extend_from_slice(&tag.to_be_bytes());
        command.extend_from_slice(&((10 + body.len()) as u32).to_be_bytes());
        command.extend_from_slice(&code.to_be_bytes());
        command.extend_from_slice(&body);

        let response = self.transport.transact(&command)?;
        if response.len() < 10 {
            return Err(Error::Malformed);
        }
        let rc = u32::from_be_bytes([response[6], response[7], response[8], response[9]]);
        if rc != 0 {
            return Err(Error::Tpm {
                command: code,
                code: rc,
            });
        }
        Ok(response)
    }
}

/// The password session with an empty password, for the owner hierarchy and
/// the storage key, which have none.
fn password() -> Vec<u8> {
    auth(PASSWORD)
}

/// A session's entry in a command's authorization area, with no nonce and no
/// HMAC: what a password session and a policy session need.
fn auth(session: u32) -> Vec<u8> {
    auth_with(session, &[])
}

/// A session's entry carrying `password` where the HMAC goes: what a policy
/// session that passed `TPM2_PolicyPassword` takes, the password in the
/// clear, as over a password session.
fn auth_with(session: u32, password: &[u8]) -> Vec<u8> {
    let mut entry = Vec::new();
    entry.extend_from_slice(&session.to_be_bytes());
    put_sized(&mut entry, &[]); // nonce
    entry.push(0); // attributes
    put_sized(&mut entry, password); // hmac
    entry
}

/// A TPML_PCR_SELECTION of the SHA-256 PCRs `pcrs`.
fn selection(pcrs: &[u32]) -> Vec<u8> {
    let mut bitmap = [0u8; 3];
    for &pcr in pcrs {
        bitmap[(pcr / 8) as usize] |= 1 << (pcr % 8);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&SHA256.to_be_bytes());
    out.push(3);
    out.extend_from_slice(&bitmap);
    out
}

fn put_sized(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(bytes);
}

/// A response with sessions: past its header, its handles (`handles` of
/// them, here none) and the parameter area's size.
fn after_parameter_size(response: &[u8]) -> Result<Input<'_>> {
    let mut input = Input(response.get(10..).ok_or(Error::Malformed)?);
    input.u32()?;
    Ok(input)
}

struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if n > self.0.len() {
            return Err(Error::Malformed);
        }
        let (taken, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(taken)
    }

    fn u32(&mut self) -> Result<u32> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn sized(&mut self) -> Result<&'a [u8]> {
        let bytes = self.take(2)?;
        let len = u16::from_be_bytes([bytes[0], bytes[1]]) as usize;
        self.take(len)
    }
}

#[cfg(test)]
mod tests;
