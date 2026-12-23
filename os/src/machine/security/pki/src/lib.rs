// SPDX-License-Identifier: MPL-2.0

//! The PKI as it is kept, as the Key ceremony lays it out. A node keeps its
//! API server certificate, which the organization's node CA signed at
//! install, and its key, on the partition labeled `pki`. It reads the
//! organization's trust anchors from its own image ([`Anchors`]): the
//! access CA, which signs the certificates of whoever may call its API. A
//! client off the node holds its credentials: the node CA, to know a node
//! is genuine, and its own certificate and key, which the access CA
//! signed.
//!
//! What lives on the node, its identity ([`Node`]) and its image's trust
//! anchors ([`Anchors`]), is one YAML document each, what it is first
//! (`format`), then each PEM block whole, as text, byte for byte:
//!
//! ```text
//! format: node pki v1
//! server: |
//!   -----BEGIN CERTIFICATE-----
//!   ...
//! ```
//!
//! A client's credentials ([`Credentials`]) keep the older form for now, one
//! text of named sections, each a PEM block, since a person's own files in
//! their home hold them so; they become YAML with the home's own step. Each
//! kind has one form: the credentials' reader takes no YAML, and the
//! identity's and anchors' readers take no sections.
//!
//! ```text
//! # node pki v1
//! [ca]
//! -----BEGIN CERTIFICATE-----
//! ...
//! ```
//!
//! On the partition, and in the image's anchors' place, the text is
//! followed by zeros, so a blank one reads as nothing, and a write cut
//! short is missing a block or the end of one, and reads as nothing too.

use std::collections::BTreeMap;

pub mod der;

use der::{oid, seq, tlv};

/// What starts a client's credentials' text.
const MAGIC: &str = "# node pki v1\n";

/// What a node's identity says it is, its `format`.
const NODE: &str = "node pki v1";

/// What an image's trust anchors say they are, their `format`.
const ANCHORED: &str = "trust anchors v1";

/// The name the API's server certificate is for, whatever the node's
/// address: clients check the certificate against the node's CA, under
/// this name.
pub const SERVER_NAME: &str = "node";

/// What the node keeps: its API server certificate, which the node CA
/// signed at install, for [`SERVER_NAME`], and its key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub server: String,
    pub server_key: String,
}

/// What a client holds to reach a node's API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credentials {
    /// The organization's node CA certificate, which signed every node's.
    pub ca: String,
    /// The client's certificate, which the organization's access CA signed.
    pub certificate: String,
    pub key: String,
}

impl Node {
    pub fn encode(&self) -> String {
        document(
            NODE,
            &[("server", &self.server), ("server-key", &self.server_key)],
        )
    }

    /// The node's PKI in `bytes`, the start of the partition, if it's
    /// whole.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        Self::read(bytes).ok()
    }

    /// The node's PKI in `bytes`, or why not. Written at install and read
    /// by every release after, so a key it doesn't know is passed over.
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        let mut blocks = blocks(bytes, NODE, None)?;
        let mut take = |name: &str| {
            blocks
                .remove(name)
                .ok_or_else(|| format!("it has no {name}"))
        };
        Ok(Self {
            server: take("server")?,
            server_key: take("server-key")?,
        })
    }
}

// Certificate parsing establishes which lines the issuer signed. The
// Ring interprets their reach after the store supplies the behavior.
pub use permission::{
    ALL, covers, intersect, letters_and_reach, may_apply_some, may_read_config, may_read_namespace,
    valid,
};
use protocol::authority::permission;

/// Translate a published class into its contract at the protocol boundary.
pub fn may(granted: &[String], letter: char, ty: &str, class: Class) -> bool {
    permission::may(granted, letter, ty, class.behavior())
}

/// A type's class, as its schema says it (`class:`), which fixes what may
/// be done to it: state is read; config is read and changed; an intent
/// with a lifetime is run; a secret is read, only by a permission naming
/// its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    State,
    Config,
    Intent,
    Secret,
}

impl Class {
    /// The letters a type of this class allows.
    pub fn letters(self) -> &'static [char] {
        permission::letters(self.behavior())
    }

    /// Translate a decoded class to the behavior the Ring evaluates.
    pub fn behavior(self) -> protocol::foundation::Behavior {
        use protocol::foundation::Behavior;
        match self {
            Class::State => Behavior::Observation,
            Class::Config => Behavior::Configuration,
            Class::Intent => Behavior::Request,
            Class::Secret => Behavior::Secret,
        }
    }

    /// The class a schema's `class:` line names, an intent with
    /// `lifetime:` being one that runs.
    pub fn of_schema(schema: &str) -> Option<Self> {
        let class = schema
            .lines()
            .find_map(|line| line.strip_prefix("class: "))?
            .trim();
        let lifetime = schema.lines().any(|line| line.starts_with("lifetime: "));
        Some(match (class, lifetime) {
            ("state", _) => Class::State,
            ("secret", _) => Class::Secret,
            ("intent", true) => Class::Intent,
            ("intent", false) => Class::Config,
            _ => return None,
        })
    }
}

/// The permissions extension's identifier, as its DER value: the OID
/// 2.25.311201813172922912669569455971236974231, made from the UUID
/// ea1f4a00-bc77-407b-938a-228ed5220e97 (ITU-T X.667), which needs no
/// registration. Its value is a SEQUENCE of UTF8Strings, one a permission.
pub const PERMISSIONS_OID: [u8; 20] = [
    0x69, 0x83, 0xd4, 0x9f, 0xa5, 0x80, 0x97, 0xc7, 0xba, 0x81, 0xf7, 0x93, 0xc5, 0x88, 0xd1, 0xed,
    0xa9, 0x88, 0x9d, 0x17,
];

/// What a signer of config may sign: the permissions its certificate
/// carries, `w` on the types it may sign, as a person's say what they may
/// apply.
/// A certificate without the permissions extension holds none.
pub fn signer_permissions(certificate: &[u8]) -> Vec<String> {
    permissions(certificate)
}

/// Read only grants the issuer wrote in the Ring's permission grammar.
/// An unknown line grants nothing. Other valid lines keep their exact
/// reach. A certificate without the permissions extension grants nothing.
pub fn permissions(certificate: &[u8]) -> Vec<String> {
    extension(certificate, &PERMISSIONS_OID)
        .and_then(|value| {
            let (tag, mut list, _) = element(value)?;
            (tag == 0x30).then_some(())?;
            let mut out = Vec::new();
            while !list.is_empty() {
                let (tag, name, rest) = element(list)?;
                if tag == 0x0c
                    && let Ok(line) = std::str::from_utf8(name)
                    && valid(line).is_ok()
                {
                    out.push(line.to_owned());
                }
                list = rest;
            }
            Some(out)
        })
        .unwrap_or_default()
}

/// The common name of `certificate`'s subject, an X.509 certificate in
/// DER: who it was issued to, such as `admin`.
pub fn name(certificate: &[u8]) -> Option<String> {
    let (_, certificate, _) = element(certificate)?;
    let (_, mut fields, _) = element(certificate)?;
    // tbsCertificate: an optional [0] version, then the serial, the
    // signature's algorithm, the issuer, the validity and the subject.
    let (tag, _, rest) = element(fields)?;
    if tag == 0xa0 {
        fields = rest;
    }
    for _ in 0..4 {
        fields = element(fields)?.2;
    }
    let (_, mut names, _) = element(fields)?;
    // A SEQUENCE of SETs of (OID, value); commonName is 2.5.4.3.
    while !names.is_empty() {
        let (_, set, rest) = element(names)?;
        let (_, pair, _) = element(set)?;
        let (tag, oid, after) = element(pair)?;
        if tag == 0x06 && oid == [0x55, 0x04, 0x03] {
            let (_, value, _) = element(after)?;
            return Some(String::from_utf8_lossy(value).into_owned());
        }
        names = rest;
    }
    None
}

/// The value of the extension whose OID is `oid` in `certificate`.
fn extension<'a>(certificate: &'a [u8], oid: &[u8]) -> Option<&'a [u8]> {
    let (_, certificate, _) = element(certificate)?;
    let (_, mut fields, _) = element(certificate)?;
    // tbsCertificate's fields; the extensions are its [3].
    while !fields.is_empty() {
        let (tag, value, rest) = element(fields)?;
        if tag == 0xa3 {
            let (_, mut extensions, _) = element(value)?;
            while !extensions.is_empty() {
                let (_, extension, rest) = element(extensions)?;
                let (tag, id, mut after) = element(extension)?;
                if tag == 0x06 && id == oid {
                    // An optional `critical`, then the value's OCTET STRING.
                    let (tag, value, rest) = element(after)?;
                    if tag == 0x01 {
                        after = rest;
                        return element(after).map(|(_, value, _)| value);
                    }
                    return Some(value);
                }
                extensions = rest;
            }
            return None;
        }
        fields = rest;
    }
    None
}

/// The DER element at the start of `der`: its tag, its value, and what
/// follows it.
fn element(der: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let tag = *der.first()?;
    let first = *der.get(1)? as usize;
    let (length, at) = if first < 0x80 {
        (first, 2)
    } else {
        let bytes = first & 0x7f;
        let length = der
            .get(2..2 + bytes)?
            .iter()
            .fold(0usize, |length, byte| length << 8 | *byte as usize);
        (length, 2 + bytes)
    };
    Some((tag, der.get(at..at + length)?, &der[at + length..]))
}

/// The trust anchors an organization stamps into each image it signs
/// (`cargo xtask stamp`): the project's release key, which signs the
/// releases a node may take, the organization's access CA, which signs
/// the certificates of whoever may call the node's API, and its node CA,
/// which signed every node's, so a node knows its cluster's members by
/// it. The node reads them
/// from [`ANCHORS`], inside the signed image it booted, so nothing on its
/// disk can change them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anchors {
    /// The release key this image was stamped with, which a release that
    /// carries no certificate of its own is checked against.
    pub release: String,
    /// The project's release root, which certifies release keys: a release
    /// carrying its key's certificate is taken when the root certified it
    /// and config hasn't revoked it, so a new release key needs no
    /// reinstall. Images stamped before it was an anchor have none.
    pub release_root: Option<String>,
    pub access: String,
    /// The config CA's certificate, if the organization signs its config:
    /// then the node takes config only signed by a certificate it issued.
    pub config: Option<String>,
    /// The node CA's certificate, which signed every node's own: a node
    /// takes another as one of the organization's by it. Images stamped
    /// before it was an anchor have none.
    pub node: Option<String>,
    /// The organization's db certificate, which signed every image it
    /// stamped and the stamp beside it: a node vouches for another's image
    /// when db signed its stamp. Images stamped before it was an anchor
    /// have none.
    pub db: Option<String>,
}

/// Where the node finds its trust anchors: a file in the initramfs, which
/// is inside the signed image.
pub const ANCHORS: &str = "/etc/node/anchors";

/// The file's size, which stamping keeps: the anchors' text, then zeros.
pub const ANCHORS_SIZE: usize = 16 << 10;

/// The keys an image's anchors may give.
const ANCHOR_KEYS: [&str; 6] = ["release", "release-root", "access", "config", "node", "db"];

impl Anchors {
    pub fn encode(&self) -> String {
        let mut sections = vec![
            ("release", self.release.as_str()),
            ("access", self.access.as_str()),
        ];
        if let Some(root) = &self.release_root {
            sections.push(("release-root", root));
        }
        if let Some(config) = &self.config {
            sections.push(("config", config));
        }
        if let Some(node) = &self.node {
            sections.push(("node", node));
        }
        if let Some(db) = &self.db {
            sections.push(("db", db));
        }
        document(ANCHORED, &sections)
    }

    /// The anchors in `bytes`, if stamped: an image that wasn't holds none.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        Self::read(bytes).ok()
    }

    /// The anchors in `bytes`, or why not. Read only by the release they
    /// were stamped into, so a key it doesn't know is refused, by name.
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        let mut blocks = blocks(bytes, ANCHORED, Some(&ANCHOR_KEYS))?;
        let release = blocks.remove("release").ok_or("it has no release")?;
        let access = blocks.remove("access").ok_or("it has no access")?;
        Ok(Self {
            release,
            release_root: blocks.remove("release-root"),
            access,
            config: blocks.remove("config"),
            node: blocks.remove("node"),
            db: blocks.remove("db"),
        })
    }
}

impl Credentials {
    pub fn encode(&self) -> String {
        encode(&[
            ("ca", &self.ca),
            ("certificate", &self.certificate),
            ("key", &self.key),
        ])
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut sections = decode(bytes)?;
        Some(Self {
            ca: sections.remove("ca")?,
            certificate: sections.remove("certificate")?,
            key: sections.remove("key")?,
        })
    }
}

/// `format` and `blocks`, each a PEM block whole, as one YAML document,
/// through YAML's own writer.
fn document(format: &str, blocks: &[(&str, &str)]) -> String {
    let mut fields = vec![("format".to_owned(), yaml::Value::Scalar(format.to_owned()))];
    fields.extend(
        blocks
            .iter()
            .map(|(name, pem)| ((*name).to_owned(), yaml::Value::Scalar((*pem).to_owned()))),
    );
    yaml::render(&yaml::Value::Map(fields))
}

/// The PEM blocks in `bytes`, up to the first zero, a YAML document of
/// `format`, or why not: `format` first and exactly that, each other key a
/// text that is one whole PEM block, and, where `known` names the keys it
/// may give, none other.
fn blocks(
    bytes: &[u8],
    format: &str,
    known: Option<&[&str]>,
) -> Result<BTreeMap<String, String>, String> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let text = std::str::from_utf8(&bytes[..end]).map_err(|_| "it isn't text".to_owned())?;
    if text.trim().is_empty() {
        return Err("it holds nothing".to_owned());
    }
    let mut documents = yaml::parse(text).map_err(|why| format!("it is not YAML: {why}"))?;
    let fields = match documents.pop() {
        Some((_, yaml::Value::Map(fields))) if documents.is_empty() => fields,
        _ => return Err("it is not YAML: it is one map".to_owned()),
    };
    match fields.first() {
        Some((key, yaml::Value::Scalar(said))) if key == "format" && said == format => {}
        _ => return Err(format!("it isn't a {format}")),
    }
    let mut blocks = BTreeMap::new();
    for (name, value) in fields.into_iter().skip(1) {
        let known_here = known.is_none_or(|known| known.contains(&name.as_str()));
        if !known_here {
            return Err(format!("{name} isn't a key it has"));
        }
        let yaml::Value::Scalar(pem) = value else {
            if known.is_none() {
                continue;
            }
            return Err(format!("{name} isn't a PEM block"));
        };
        let one = pem.starts_with("-----BEGIN ")
            && pem.trim_end().ends_with("-----")
            && pem.matches("-----BEGIN ").count() == 1;
        if !one {
            if known.is_none() && !["server", "server-key"].contains(&name.as_str()) {
                continue;
            }
            return Err(format!("{name} isn't one PEM block"));
        }
        blocks.insert(name, pem);
    }
    Ok(blocks)
}

fn encode(sections: &[(&str, &str)]) -> String {
    let mut text = MAGIC.to_owned();
    for (name, pem) in sections {
        text.push_str(&format!("[{name}]\n{}\n", pem.trim_end()));
    }
    text
}

/// The sections in `bytes`, up to the first zero, each a whole PEM block.
fn decode(bytes: &[u8]) -> Option<BTreeMap<String, String>> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let text = std::str::from_utf8(&bytes[..end]).ok()?;
    let mut sections = BTreeMap::new();
    let mut current: Option<(String, String)> = None;
    for line in text.strip_prefix(MAGIC)?.lines() {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.extend(current.replace((name.to_owned(), String::new())));
        } else {
            let (_, pem) = current.as_mut()?;
            pem.push_str(line);
            pem.push('\n');
        }
    }
    sections.extend(current);
    // A section cut short has no end line.
    sections
        .values()
        .all(|pem| pem.starts_with("-----BEGIN ") && pem.trim_end().ends_with("-----"))
        .then_some(sections)
}

/// ECDSA with SHA-256, as a certificate names its signature's algorithm.
fn ecdsa_sha256() -> Vec<u8> {
    seq(&[&oid(&[1, 2, 840, 10045, 4, 3, 2])])
}

/// A P-256 public key, `point` uncompressed, as a certificate holds it.
pub fn key_info(point: &[u8]) -> Vec<u8> {
    seq(&[
        &seq(&[
            &oid(&[1, 2, 840, 10045, 2, 1]),
            &oid(&[1, 2, 840, 10045, 3, 1, 7]),
        ]),
        &tlv(0x03, &[&[0u8][..], point].concat()),
    ])
}

/// The validity every certificate here has, 1975 to 4096, as the
/// ceremony's: none depends on a clock.
pub fn validity() -> Vec<u8> {
    seq(&[&tlv(0x17, b"750101000000Z"), &tlv(0x18, b"40960101000000Z")])
}

/// A certificate: `tbs`, what its signature covers, and `signature`, ECDSA
/// P-256 over SHA-256 in DER, which its issuer made over it.
pub fn signed(tbs: &[u8], signature: &[u8]) -> Vec<u8> {
    seq(&[
        tbs,
        &ecdsa_sha256(),
        &tlv(0x03, &[&[0u8][..], signature].concat()),
    ])
}

/// What a node's temporary certificate in install mode covers, for its
/// own key to sign: version 3, `serial`, its own issuer, for
/// [`SERVER_NAME`], the P-256 key `point`, and a server's key usage. It
/// lives as long as the install call: nothing trusts it but a person who
/// compared its [`code`] with the node's console.
pub fn install_certificate(point: &[u8], serial: [u8; 16]) -> Vec<u8> {
    let name = seq(&[&der::set(&[&seq(&[
        &oid(&[2, 5, 4, 3]),
        &tlv(0x0c, SERVER_NAME.as_bytes()),
    ])])]);
    let extension = |arcs: &[u64], critical: bool, value: &[u8]| {
        let mut parts = vec![oid(arcs)];
        if critical {
            parts.push(vec![0x01, 0x01, 0xff]);
        }
        parts.push(tlv(0x04, value));
        tlv(0x30, &parts.concat())
    };
    let extensions = seq(&[
        // basicConstraints: not a CA.
        &extension(&[2, 5, 29, 19], true, &seq(&[])),
        // keyUsage: digitalSignature.
        &extension(&[2, 5, 29, 15], true, &[0x03, 0x02, 0x07, 0x80]),
        // extKeyUsage: serverAuth.
        &extension(
            &[2, 5, 29, 37],
            false,
            &seq(&[&oid(&[1, 3, 6, 1, 5, 5, 7, 3, 1])]),
        ),
        // subjectAltName: the server's name.
        &extension(
            &[2, 5, 29, 17],
            false,
            &seq(&[&tlv(0x82, SERVER_NAME.as_bytes())]),
        ),
    ]);
    let mut serial = serial;
    serial[0] = (serial[0] & 0x7f) | 0x01;
    seq(&[
        &tlv(0xa0, &[0x02, 0x01, 0x02]),
        &tlv(0x02, &serial),
        &ecdsa_sha256(),
        &name,
        &validity(),
        &name,
        &key_info(point),
        &tlv(0xa3, &extensions),
    ])
}

/// What a person compares to know a node in install mode by: the first 80
/// bits of the SHA-256, `sha256`, of its certificate, as 16 letters and
/// digits in groups of four, in Crockford's base 32, which leaves out
/// letters read as digits.
pub fn code(certificate: &[u8], sha256: impl Fn(&[u8]) -> [u8; 32]) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let hash = sha256(certificate);
    let bits = hash[..10]
        .iter()
        .fold(0u128, |bits, &byte| bits << 8 | u128::from(byte));
    let letters: Vec<char> = (0..16)
        .map(|n| ALPHABET[(bits >> (75 - 5 * n) & 0x1f) as usize] as char)
        .collect();
    letters
        .chunks(4)
        .map(|group| group.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("-")
}

#[cfg(test)]
mod tests {

    #[test]
    fn certificates_only_grant_the_signed_letters_and_reach() {
        // Exercise the DER reader shared by API callers and config signers.
        // A broad, unrecognized line cannot expand a valid narrow grant.
        let certificate = |lines: &[&str]| {
            let grants = lines
                .iter()
                .flat_map(|line| tlv(0x0c, line.as_bytes()))
                .collect::<Vec<_>>();
            let extension = seq(&[
                &tlv(0x06, &PERMISSIONS_OID),
                &tlv(0x04, &tlv(0x30, &grants)),
            ]);
            seq(&[&seq(&[&tlv(0xa3, &seq(&[&extension]))])])
        };
        let words = certificate(&[
            "read",
            "apply",
            "apply:network",
            "power",
            "upgrade",
            "generate",
            "recovery",
            "probe",
            "reset",
            "purge",
        ]);
        assert!(permissions(&words).is_empty());
        assert!(signer_permissions(&words).is_empty());

        let mixed = certificate(&["apply", "w:network.Route", "upgrade", "x:node.Reboot"]);
        let held = permissions(&mixed);
        assert_eq!(held, ["w:network.Route", "x:node.Reboot"]);
        assert_eq!(signer_permissions(&mixed), held);
        assert!(may(
            &held,
            'w',
            "network.Route.v1.configuration",
            Class::Config
        ));
        assert!(!may(
            &held,
            'w',
            "network.Link.v1.configuration",
            Class::Config
        ));
        assert!(!may(&held, 'x', "boot.Upgrade.v1.action", Class::Intent));
    }

    #[test]
    fn a_code_is_the_hash_s_first_80_bits() {
        assert_eq!(super::code(b"", |_| [0; 32]), "0000-0000-0000-0000");
        assert_eq!(super::code(b"", |_| [0xff; 32]), "ZZZZ-ZZZZ-ZZZZ-ZZZZ");
        let mut hash = [0; 32];
        hash[0] = 0x08;
        hash[9] = 0x1f;
        assert_eq!(super::code(b"", |_| hash), "1000-0000-0000-000Z");
    }

    #[test]
    fn a_reach_is_a_types_first_segments() {
        let granted = |list: &[&str]| list.iter().map(|p| p.to_string()).collect::<Vec<_>>();
        let config = super::Class::Config;
        let inference = granted(&["r", "w:inference"]);
        assert!(super::may(
            &inference,
            'w',
            "inference.Model.v1.configuration",
            config
        ));
        assert!(!super::may(
            &inference,
            'w',
            "network.Link.v1.configuration",
            config
        ));
        let models = granted(&["w:inference.Model"]);
        assert!(super::may(&models, 'w', "inference.Model.v2", config));
        assert!(!super::may(&models, 'w', "inference.Agent.v1", config));
        assert!(!super::may(
            &granted(&["w:infer"]),
            'w',
            "inference.Model.v1.configuration",
            config
        ));
        assert!(super::may_apply_some(&models) && !super::may_apply_some(&granted(&["r"])));
        assert!(super::may_read_config(&models, Some("inference")));
        assert!(!super::may_read_config(&models, Some("network")));
        assert!(!super::may_read_config(&models, None));
        assert!(super::may_read_config(&granted(&["r"]), None));
        for good in [
            "r",
            "rwx",
            "w:network",
            "x:network.Reset",
            "r:trust.Recovery",
        ] {
            assert_eq!(super::valid(good), Ok(()), "{good}");
        }
        for bad in [
            "read",
            "apply",
            "models",
            "w:inference.Model.v1.configuration",
            "w:",
            "w:a..b",
        ] {
            assert!(super::valid(bad).is_err(), "{bad}");
        }
    }

    use super::*;

    /// The rule over every class and letter, with and without a reach,
    /// and a secret that neither a namespace's permission nor bare letters
    /// reach.
    /// Every class, every letter, every set of held letters, and every
    /// reach a type could meet (none, its namespace, its kind, another
    /// namespace, another kind), against the rule written out on its own:
    /// a class allows only its letters; letters with no reach cover every
    /// type but a secret; a reach covers a type of its namespace or kind,
    /// but a secret only by its kind; and `w` reads the config of what it
    /// reaches, and nothing else there.
    #[test]
    fn may_agrees_with_the_rule_for_every_class_letter_and_reach() {
        use Class::*;
        let types = [
            ("network.Link.v1.state", State),
            ("network.Link.v1.configuration", Config),
            ("network.Reset.v1.action", Intent),
            ("trust.Recovery.v1.secret", Secret),
        ];
        let held_sets = ["", "r", "w", "x", "rw", "rx", "wx", "rwx"];
        for (r#type, class) in types {
            let namespace = r#type.split('.').next().unwrap();
            let kind = r#type.split('.').take(2).collect::<Vec<_>>().join(".");
            let reaches = [
                None,
                Some(namespace.to_owned()),
                Some(kind.clone()),
                Some("elsewhere".to_owned()),
                Some(format!("{namespace}.Other")),
            ];
            for letters in held_sets {
                for reach in &reaches {
                    let permission = match reach {
                        Some(reach) => format!("{letters}:{reach}"),
                        None => letters.to_owned(),
                    };
                    let covers = |reach: &Option<String>| match reach {
                        None => class != Secret,
                        Some(reach) if class == Secret => *reach == kind,
                        Some(reach) => *reach == namespace || *reach == kind,
                    };
                    for letter in ['r', 'w', 'x'] {
                        let held = |l: char| letters.contains(l);
                        let direct = held(letter) && covers(reach);
                        // w reads its reach's namespace's config.
                        let through_w = letter == 'r'
                            && class == Config
                            && held('w')
                            && match reach {
                                None => true,
                                Some(reach) => reach.split('.').next() == Some(namespace),
                            };
                        let expected = !letters.is_empty()
                            && class.letters().contains(&letter)
                            && (direct || through_w);
                        assert_eq!(
                            may(std::slice::from_ref(&permission), letter, r#type, class),
                            expected,
                            "{permission} {letter} {type} {class:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn may_follows_the_class_the_letter_and_the_reach() {
        let held = |list: &[&str]| list.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
        use Class::*;
        let cases: &[(&[&str], char, &str, Class, bool)] = &[
            // Bare letters: every type but a secret.
            (&["r"], 'r', "network.Link.v1.state", State, true),
            (&["r"], 'r', "network.Link.v1.configuration", Config, true),
            (&["r"], 'w', "network.Link.v1.configuration", Config, false),
            (&["rwx"], 'x', "node.Reboot.v1.action", Intent, true),
            (&["rwx"], 'r', "trust.Recovery.v1.secret", Secret, false),
            // A class allows only its letters.
            (&["rwx"], 'w', "network.Link.v1.state", State, false),
            (&["rwx"], 'r', "node.Reboot.v1.action", Intent, false),
            // A namespace's reach.
            (
                &["rw:network"],
                'w',
                "network.Address.v1.configuration",
                Config,
                true,
            ),
            (&["rw:network"], 'r', "network.Link.v1.state", State, true),
            (
                &["rw:network"],
                'w',
                "time.Sync.v1.configuration",
                Config,
                false,
            ),
            (
                &["rw:network"],
                'x',
                "network.Reset.v1.action",
                Intent,
                false,
            ),
            // One kind's.
            (
                &["x:network.Reset"],
                'x',
                "network.Reset.v1.action",
                Intent,
                true,
            ),
            (
                &["x:network.Reset"],
                'x',
                "network.Offer.v1.check",
                Intent,
                false,
            ),
            (&["x:net"], 'x', "network.Reset.v1.action", Intent, false),
            // w reads its namespace's config, and nothing else there.
            (
                &["w:network.Link"],
                'r',
                "network.Address.v1.configuration",
                Config,
                true,
            ),
            (&["w:network"], 'r', "network.Link.v1.state", State, false),
            (&["w"], 'r', "time.Sync.v1.configuration", Config, true),
            // A secret, by its kind's name alone.
            (
                &["r:trust.Recovery"],
                'r',
                "trust.Recovery.v1.secret",
                Secret,
                true,
            ),
            (&["r:trust"], 'r', "trust.Recovery.v1.secret", Secret, false),
            (
                &["rw:trust.Recovery"],
                'r',
                "trust.Recovery.v1.secret",
                Secret,
                true,
            ),
            // Nothing held, or an old word: nothing.
            (&[], 'r', "network.Link.v1.state", State, false),
            (&["read"], 'r', "network.Link.v1.state", State, false),
            (
                &["apply"],
                'w',
                "network.Link.v1.configuration",
                Config,
                false,
            ),
        ];
        for (granted, letter, r#type, class, expected) in cases {
            assert_eq!(
                may(&held(granted), *letter, r#type, *class),
                *expected,
                "{granted:?} {letter} {type} {class:?}"
            );
        }
    }

    #[test]
    fn a_schema_says_its_class() {
        assert_eq!(Class::of_schema("class: state\n"), Some(Class::State));
        assert_eq!(Class::of_schema("class: secret\n"), Some(Class::Secret));
        assert_eq!(
            Class::of_schema("class: intent\ntype: map\n"),
            Some(Class::Config)
        );
        assert_eq!(
            Class::of_schema("class: intent\nlifetime: 3600\n"),
            Some(Class::Intent)
        );
        assert_eq!(Class::of_schema("type: map\n"), None);
    }

    #[test]
    fn reading_a_namespace_requires_its_exact_reach_or_a_global_read() {
        for namespace in [
            "lab",
            "lab.tools",
            "lab.tools.remote",
            "lab.schema",
            "lab.series",
        ] {
            assert!(may_read_namespace(&["r".into()], namespace));
            assert!(may_read_namespace(&[format!("rx:{namespace}")], namespace));
            for permission in [
                format!("wx:{namespace}"),
                format!("r:{namespace}.Run"),
                format!("r:{namespace}.schema"),
                "r:other".to_owned(),
            ] {
                assert!(!may_read_namespace(&[permission], namespace));
            }
            for parent in namespace.match_indices('.').map(|(i, _)| &namespace[..i]) {
                assert!(!may_read_namespace(&[format!("r:{parent}")], namespace));
                assert!(!may_read_namespace(&[format!("r:{namespace}")], parent));
            }
        }
        assert!(!may_read_namespace(&["r:lab.Run".into()], "lab.Run"));
    }

    #[test]
    fn a_nested_namespace_never_inherits_or_lends_permissions() {
        for (parent, child) in [("lab", "lab.tools"), ("lab.tools", "lab.tools.remote")] {
            let grants = |reach: &str| vec![format!("rwx:{reach}")];
            let kind = format!("{child}.Run");
            let name = format!("{kind}.v1");
            for (letter, class) in [
                ('r', Class::State),
                ('r', Class::Config),
                ('w', Class::Config),
                ('x', Class::Intent),
            ] {
                assert!(!may(&grants(parent), letter, &name, class));
                assert!(may(&grants(child), letter, &name, class));
                assert!(may(&grants(&kind), letter, &name, class));
                assert!(!may(
                    &grants(child),
                    letter,
                    &format!("{parent}.Run.v1"),
                    class
                ));
            }
            assert!(!may(&grants(child), 'r', &name, Class::Secret));
            assert!(may(&grants(&kind), 'r', &name, Class::Secret));
            assert!(!may_read_config(&grants(parent), Some(child)));
            assert!(!may_read_config(&grants(child), Some(parent)));
            assert!(may_read_config(&grants(&kind), Some(child)));
            assert!(!covers(&format!("rwx:{parent}"), &format!("r:{child}")));
            assert!(covers(&format!("rwx:{child}"), &format!("r:{kind}")));
            assert!(intersect(&grants(parent), &grants(child)).is_empty());
            assert!(intersect(&grants(parent), &grants(&kind)).is_empty());
            assert_eq!(intersect(&grants(child), &grants(&kind)), grants(&kind));
        }
        for bad in [
            "w:lab..tools",
            "x:lab.Run.tools",
            "r:lab.tools.Run.v1",
            "x:lab.tools.",
        ] {
            assert!(valid(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_permission_is_letters_and_a_reach() {
        assert_eq!(letters_and_reach("rw:network"), Ok(("rw", Some("network"))));
        assert_eq!(
            letters_and_reach("x:network.Reset"),
            Ok(("x", Some("network.Reset")))
        );
        assert_eq!(letters_and_reach("r"), Ok(("r", None)));
        assert!(letters_and_reach("rr").is_err());
        assert!(letters_and_reach("read").is_err());
        assert!(letters_and_reach("w:network.Link.v1.configuration").is_err());
        assert!(letters_and_reach("w:").is_err());
    }

    fn pem(label: &str) -> String {
        format!("-----BEGIN {label}-----\nAAAA\n-----END {label}-----\n")
    }

    fn node() -> Node {
        Node {
            server: pem("CERTIFICATE"),
            server_key: pem("PRIVATE KEY"),
        }
    }

    #[test]
    fn the_node_and_credentials_round_trip() {
        let node = node();
        let mut bytes = node.encode().into_bytes();
        bytes.resize(4096, 0);
        assert_eq!(Node::decode(&bytes), Some(node));
        let admin = Credentials {
            ca: pem("CERTIFICATE"),
            certificate: pem("CERTIFICATE"),
            key: pem("PRIVATE KEY"),
        };
        assert_eq!(Credentials::decode(admin.encode().as_bytes()), Some(admin));
        let anchors = Anchors {
            release: pem("CERTIFICATE"),
            release_root: Some(pem("CERTIFICATE")),
            access: pem("CERTIFICATE"),
            config: Some(pem("CERTIFICATE")),
            node: Some(pem("CERTIFICATE")),
            db: Some(pem("CERTIFICATE")),
        };
        assert_eq!(Anchors::decode(anchors.encode().as_bytes()), Some(anchors));
    }

    #[test]
    fn a_blank_or_cut_short_partition_holds_nothing() {
        assert_eq!(Node::decode(&[0; 4096]), None);
        let text = node().encode();
        // Cut inside the last section, and before it.
        assert_eq!(Node::decode(&text.as_bytes()[..text.len() - 10]), None);
        let before = text.rfind("server-key:").unwrap();
        assert_eq!(Node::decode(&text.as_bytes()[..before]), None);
    }

    /// The identity and the anchors are YAML, what they are first: each
    /// PEM block comes back byte for byte, with zeros after the text as on
    /// the partition; the old sectioned form is refused as not YAML; a key
    /// the identity doesn't know is passed over, and one the anchors don't
    /// know is refused; and a client's credentials keep their sections.
    #[test]
    fn the_identity_and_anchors_are_yaml_and_keep_each_pem_byte_for_byte() {
        let node = node();
        let text = node.encode();
        assert!(text.starts_with("format: node pki v1\n"), "{text}");
        let mut partition = text.clone().into_bytes();
        partition.resize(64 << 10, 0);
        let read = Node::read(&partition).unwrap();
        assert_eq!(read.server.as_bytes(), node.server.as_bytes());
        assert_eq!(read.server_key.as_bytes(), node.server_key.as_bytes());
        // The old form, sections under the magic line, reads as nothing.
        let old = encode(&[("server", &node.server), ("server-key", &node.server_key)]);
        assert!(
            Node::read(old.as_bytes())
                .unwrap_err()
                .contains("it is not YAML")
        );
        // A later release's key is passed over; a block that isn't one is
        // refused by name.
        assert_eq!(
            Node::read(format!("{text}place: rack 4\n").as_bytes()),
            Ok(node.clone())
        );
        let two = text.replacen(
            "server: |",
            "server: |\n  -----BEGIN CERTIFICATE-----\n  x\n  -----END CERTIFICATE-----",
            1,
        );
        assert!(Node::read(two.as_bytes()).is_err());
        // Another kind's document is no identity.
        assert!(
            Node::read(
                text.replacen("node pki v1", "trust anchors v1", 1)
                    .as_bytes()
            )
            .is_err()
        );

        let anchors = Anchors {
            release: pem("CERTIFICATE"),
            release_root: None,
            access: pem("CERTIFICATE"),
            config: None,
            node: Some(pem("CERTIFICATE")),
            db: None,
        };
        let stamped = anchors.encode();
        assert!(stamped.starts_with("format: trust anchors v1\n"));
        let mut place = stamped.clone().into_bytes();
        place.resize(ANCHORS_SIZE, 0);
        assert_eq!(Anchors::read(&place), Ok(anchors.clone()));
        assert!(
            Anchors::read(format!("{stamped}place: rack 4\n").as_bytes())
                .unwrap_err()
                .contains("place isn't a key")
        );
        let old = encode(&[("release", &anchors.release), ("access", &anchors.access)]);
        assert!(
            Anchors::read(old.as_bytes())
                .unwrap_err()
                .contains("it is not YAML")
        );

        // Credentials keep their sections, and take no YAML.
        let credentials = Credentials {
            ca: pem("CERTIFICATE"),
            certificate: pem("CERTIFICATE"),
            key: pem("PRIVATE KEY"),
        };
        assert!(credentials.encode().starts_with(MAGIC));
        assert_eq!(
            Credentials::decode(credentials.encode().as_bytes()),
            Some(credentials)
        );
        assert_eq!(Credentials::decode(text.as_bytes()), None);
    }

    #[test]
    fn an_intersection_grants_only_what_both_do() {
        let list = |items: &[&str]| items.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
        // A member may ask and read models; the program asking only asks.
        let member = list(&["x:lab.Check", "r:inference"]);
        let program = list(&["x:lab", "r:inference.Model", "w:network"]);
        let both = intersect(&member, &program);
        assert_eq!(both, list(&["r:inference.Model", "x:lab.Check"]));
        assert!(may(&both, 'x', "lab.Check.v1", Class::Intent));
        assert!(!may(&both, 'r', "inference.File.v1.state", Class::State));
        assert!(!may(
            &both,
            'w',
            "network.Link.v1.configuration",
            Class::Config
        ));
        assert!(intersect(&member, &[]).is_empty());
        assert!(covers("rwx", "r:anything.At"));
        assert!(!covers("r:network", "r:networking"));
    }
}
