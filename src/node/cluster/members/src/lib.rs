// SPDX-License-Identifier: MPL-2.0

//! The cluster plugin's config and judgment: the one kind it owns,
//! `Member`, its schema and rule, and how a member's attestation is
//! appraised into a result. None of it touches the network or the TPM, so
//! it builds and is tested on any host; the plugin itself, in `main.rs`,
//! asks the members and publishes what it finds. `identity` reads the
//! credentials this node reaches other members with, for each of the
//! cluster's programs.
//!
//! The words are remote attestation's (RFC 9334, and the IETF's draft on
//! attestation results): each member is an attester, every other member
//! its verifier, and the verifier's judgment, the attestation result, has
//! a trustworthiness tier.

pub mod envelopes;
pub mod identity;

use config::{
    Document,
    owner::{Observed, Owner, Rule},
    schema::{self, Check, Field, Shape},
};

pub const NAMESPACE: &str = "cluster";
pub const MEMBER: &str = "cluster.Member.v1.configuration";
pub const MEMBER_STATE: &str = "cluster.Member.v1.state";
/// A node heard on the network that isn't a member: attested, with its
/// Member document drafted for a person to sign.
pub const CANDIDATE_STATE: &str = "cluster.Candidate.v1.state";
/// This node as the cluster knows it, `default`: its attestation key, and
/// the name of the Member document that pins it, when one does.
pub const SELF_STATE: &str = "cluster.Self.v1.state";
/// Each member's result for each envelope, `<member>.<envelope>`, kept
/// only once checked (`envelopes`).
pub const RESULT_STATE: &str = "cluster.Result.v1.state";

/// What this image's cluster needs a Member document to grant a member, for
/// the cluster's own work: delivering envelopes, reading the heads,
/// headers, contents and results a rollout passes on, and fetching the
/// releases a rollout boots (`boot.File`). Every document it
/// drafts carries them, and `cluster.Self` names them, so a client that
/// admits a node names none itself.
pub const NEEDS: [&str; 6] = [
    "x:config.Envelope",
    "r:cluster.Result",
    "r:config.Envelope",
    "r:config.Header",
    "r:config.Content",
    "r:boot.File",
];

/// The DNS-SD type nodes announce their API under, as a signed
/// `network.Service.v1.configuration` says, and the network plugin's record of each it
/// hears.
pub const SERVICE_TYPE: &str = "_node._tcp";
pub const HEARD: (&str, &str) = ("network", "network.Service.v1.state");

/// The namespace's condition, about this node alone: it can appraise its
/// members, knowing its own key and image and holding its identity. How
/// each member stands is that member's state, never this node's health,
/// so one member down doesn't make the others unready.
pub const APPRAISING: &str = "appraising";

/// How long an attestation key is, as ouro pins it: an uncompressed
/// P-256 point, `04` then its two coordinates, in hexadecimal.
const KEY_DIGITS: usize = 130;

pub const MEMBER_SPEC: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "the member's name in the cluster, such as node-1",
    },
    Field {
        name: "address",
        shape: Shape::Check(&ADDRESS),
        required: true,
        description: "where its api is: an IPv4 address or a name, then a colon and the port, such as 10.0.0.2:50000",
    },
    Field {
        name: "key",
        shape: Shape::Check(&KEY),
        required: true,
        description: concat!(
            "its TPM's attestation key, as an uncompressed P-256 point in hexadecimal, as ",
            env!("CLI"),
            " pins it"
        ),
    },
    Field {
        name: "permissions",
        shape: Shape::List(&Shape::Check(&PERMISSION)),
        required: false,
        description: "what it may do on the nodes that hold this document, spelled as a certificate's permissions, such as r:inference.Model or x:inference.Ask; held only while it is affirming and not quarantined; none unless listed",
    },
]);

/// A permission, as a certificate carries one (`pki::valid`).
const PERMISSION: Check = Check {
    format: "permission",
    check: pki::valid,
    prefix: |text| match text.split_once(':') {
        None => text.chars().all(|c| matches!(c, 'r' | 'w' | 'x')),
        Some((letters, reach)) => {
            !letters.is_empty()
                && letters.chars().all(|c| matches!(c, 'r' | 'w' | 'x'))
                && reach
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.')
        }
    },
};

/// An api's address: a host, a colon, and a port.
const ADDRESS: Check = Check {
    format: "host-port",
    check: |text| {
        let (host, port) = text
            .rsplit_once(':')
            .ok_or_else(|| format!("{text} has no port: write it as host:port"))?;
        schema::ipv4(host)
            .or_else(|_| schema::domain(host))
            .map_err(|_| format!("{host} is neither an IPv4 address nor a domain"))?;
        match port.parse::<u16>() {
            Ok(1..) if !port.starts_with('0') => Ok(()),
            _ => Err(format!("{port} is not a port, 1 to 65535")),
        }
    },
    prefix: |text| match text.rsplit_once(':') {
        None => schema::begins::ipv4_or_domain(text),
        Some((host, port)) => {
            !host.is_empty()
                && !host.ends_with('.')
                && schema::begins::ipv4_or_domain(host)
                && port.len() <= 5
                && !port.starts_with('0')
                && port.bytes().all(|b| b.is_ascii_digit())
                && (port.is_empty() || port.parse::<u16>().is_ok())
        }
    },
};

/// An attestation key: an uncompressed P-256 point in lowercase hex.
const KEY: Check = Check {
    format: "p256-point",
    check: |text| {
        if text.len() == KEY_DIGITS
            && text.starts_with("04")
            && schema::begins::hex(text, KEY_DIGITS)
        {
            Ok(())
        } else {
            Err(format!(
                "a key is {KEY_DIGITS} lowercase hexadecimal digits starting 04, an uncompressed P-256 point"
            ))
        }
    },
    prefix: |text| {
        "04".starts_with(text) || (text.starts_with("04") && schema::begins::hex(text, KEY_DIGITS))
    },
};

/// What the cluster's config must keep: membership is admitted by the
/// organization's config signers alone, so a node that takes unsigned
/// config holds no members; and each member is known by its own key, since
/// a node finds itself in the list by its key, and one key on two members
/// would let one stand in for the other.
pub const RULES: [Rule; 2] = [
    Rule {
        name: "signed",
        description: "a node whose image names a config CA, so only signed config admits members",
        kinds: &[MEMBER],
        holds: signed_here,
    },
    Rule {
        name: "distinct",
        description: "each member's own attestation key, no two members with the same",
        kinds: &[MEMBER],
        holds: |documents, _| distinct(documents),
    },
];

/// Whether no two members `documents` name share a key.
pub fn distinct(documents: &[Document]) -> bool {
    let mut keys: Vec<Vec<u8>> = members(documents).into_iter().map(|m| m.key).collect();
    let count = keys.len();
    keys.sort();
    keys.dedup();
    keys.len() == count
}

fn signed_here(documents: &[Document], _: &mut Observed) -> bool {
    signed(documents, std::fs::read(pki::ANCHORS).ok().as_deref())
}

/// Whether `documents` keep the `signed` rule on a node whose anchors are
/// `anchors`: no members at all, or anchors that name a config CA.
pub fn signed(documents: &[Document], anchors: Option<&[u8]>) -> bool {
    documents.is_empty()
        || anchors
            .and_then(pki::Anchors::decode)
            .is_some_and(|anchors| anchors.config.is_some())
}

/// The owner of the `cluster` namespace.
pub fn owner() -> Owner {
    Owner::new(&NAMESPACE_DESCRIBED, &[const { config::schema::Kind::new(MEMBER, "a member of the node's cluster: its API's address, its TPM's attestation key, and what it may do here", &MEMBER_SPEC) }]).with_rules(&RULES)
}

/// A member, as its document says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    pub address: String,
    /// Its attestation key, the point's bytes.
    pub key: Vec<u8>,
    /// What it may do on this node, as its document lists: held only while
    /// it affirms and isn't quarantined.
    pub permissions: Vec<String>,
}

/// The members `documents` name.
pub fn members(documents: &[Document]) -> Vec<Member> {
    documents
        .iter()
        .filter(|document| document.kind == "Member")
        .filter_map(|document| {
            let text = |field: &str| Some(document.spec.get(field)?.as_str()?.to_owned());
            let permissions = match document.spec.get("permissions") {
                Some(config::yaml::Value::List(items)) => items
                    .iter()
                    .filter_map(|item| Some(item.as_str()?.to_owned()))
                    .collect(),
                _ => Vec::new(),
            };
            Some(Member {
                name: document.name.clone()?,
                address: text("address")?,
                key: unhex(&text("key")?)?,
                permissions,
            })
        })
        .collect()
}

/// A trustworthiness tier, as the IETF's attestation results name them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// The evidence checks out, and shows nothing to doubt.
    Affirming,
    /// It checks out, but shows something a person should look at.
    Warning,
    /// It doesn't check out, or shows what this node won't trust.
    Contraindicated,
    /// Nothing to judge: no answer.
    None,
}

impl Tier {
    pub fn word(self) -> &'static str {
        match self {
            Tier::Affirming => "affirming",
            Tier::Warning => "warning",
            Tier::Contraindicated => "contraindicated",
            Tier::None => "none",
        }
    }
}

/// The appraisal's result: the tier and why, with what the evidence
/// showed, if it verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Appraisal {
    pub tier: Tier,
    pub reason: String,
    pub image: Option<[u8; 32]>,
    /// The release it runs, when its organization's stamp vouched for it.
    pub release: Option<String>,
    pub history: Option<[u8; 32]>,
    /// Whether the evidence proves tampering: it doesn't verify, or it's
    /// signed by another key than the one pinned. Only that quarantines a
    /// member; an image this node doesn't vouch for may be a release it
    /// hasn't taken yet.
    pub tampered: bool,
}

/// What came of asking a member to attest.
pub enum Answer {
    /// No answer: it couldn't be reached, or didn't reply in time.
    Silent(String),
    /// Evidence that didn't verify, and why.
    Refuted(String),
    /// Evidence that verified.
    Verified(attest::Verified),
}

/// Appraises `answer` from a member whose document pins `key`, by this
/// node's policy: it vouches for the images in `vouched` (its own), and
/// for any its organization stamped, which trust found the member's shown
/// release to be (`attest::vouch`).
pub fn appraise(key: &[u8], vouched: &[[u8; 32]], answer: Answer) -> Appraisal {
    let verified = match answer {
        Answer::Silent(why) => return judged(Tier::None, why, None),
        Answer::Refuted(why) => {
            return Appraisal {
                tampered: true,
                ..judged(Tier::Contraindicated, why, None)
            };
        }
        Answer::Verified(verified) => verified,
    };
    let (image, history) = (verified.image, verified.history);
    let release = verified.release.clone().and_then(Result::ok);
    let result = |tier, reason: &str| Appraisal {
        tier,
        reason: reason.to_owned(),
        image,
        release: release.clone(),
        history,
        tampered: false,
    };
    if verified.key != key {
        return Appraisal {
            tampered: true,
            ..result(
                Tier::Contraindicated,
                "its attestation key isn't the one its Member document pins",
            )
        };
    }
    let stamped = matches!(verified.release, Some(Ok(_)));
    if !stamped && !image.is_some_and(|image| vouched.contains(&image)) {
        let why = match &verified.release {
            Some(Err(why)) => format!("it booted an image this node doesn't vouch for: {why}"),
            _ => "it booted an image this node doesn't vouch for, and showed no stamp".to_owned(),
        };
        return result(Tier::Contraindicated, &why);
    }
    if verified.recovered {
        return result(
            Tier::Warning,
            "break-glass recovery was used and not yet acknowledged",
        );
    }
    if !verified.locked {
        return result(Tier::Warning, "its disk keys weren't locked");
    }
    result(Tier::Affirming, "")
}

fn judged(tier: Tier, reason: String, image: Option<[u8; 32]>) -> Appraisal {
    Appraisal {
        tier,
        reason,
        image,
        release: None,
        history: None,
        tampered: false,
    }
}

/// A member's standing with this node: its last appraisal, and whether
/// this node quarantines it. Quarantine holds once a member's evidence
/// proves tampering, whatever later appraisals say, until its Member
/// document changes (it is admitted again); a member only contraindicated,
/// such as one on an image this node doesn't vouch for, stands as its
/// latest appraisal says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Standing {
    pub member: Member,
    pub appraisal: Appraisal,
    pub quarantined: bool,
    /// When it was appraised, in UTC, as the store writes times.
    pub appraised: String,
    /// The SHA-256 of the certificate it showed in the session its quote
    /// was bound to, while it affirms: how a call from it is known as its.
    pub certificate: Option<[u8; 32]>,
}

impl Standing {
    /// A member as admitted, before it is asked.
    pub fn admitted(member: Member) -> Self {
        Standing {
            member,
            appraisal: judged(Tier::None, "not asked yet".to_owned(), None),
            quarantined: false,
            appraised: String::new(),
            certificate: None,
        }
    }

    /// The standing after `appraisal`, at `time`, of a member that showed
    /// the certificate whose SHA-256 is `certificate`: kept only while it
    /// affirms.
    pub fn after(&mut self, appraisal: Appraisal, certificate: Option<[u8; 32]>, time: String) {
        self.quarantined |= appraisal.tampered;
        self.certificate = certificate.filter(|_| appraisal.tier == Tier::Affirming);
        self.appraisal = appraisal;
        self.appraised = time;
    }

    /// The member's observed state, `cluster.Member.v1.state/<name>`.
    pub fn state(&self) -> store::Written {
        let mut lines = vec![(
            config::field!(MEMBERS, "tier"),
            self.appraisal.tier.word().to_owned(),
        )];
        if !self.appraisal.reason.is_empty() {
            lines.push((
                config::field!(MEMBERS, "reason"),
                self.appraisal.reason.clone(),
            ));
        }
        if let Some(image) = self.appraisal.image {
            lines.push((
                config::field!(MEMBERS, "image"),
                format!("sha256:{}", hex(&image)),
            ));
        }
        if let Some(release) = &self.appraisal.release {
            lines.push((config::field!(MEMBERS, "release"), release.clone()));
        }
        if let Some(history) = self.appraisal.history {
            lines.push((config::field!(MEMBERS, "history"), hex(&history)));
        }
        if let Some(certificate) = self.certificate {
            lines.push((
                config::field!(MEMBERS, "certificate"),
                format!("sha256:{}", hex(&certificate)),
            ));
            // What its session may do here: its document's permissions,
            // while it affirms and isn't quarantined, and nothing otherwise.
            if !self.quarantined {
                for permission in &self.member.permissions {
                    lines.push((config::field!(MEMBERS, "permission"), permission.clone()));
                }
            }
        }
        if !self.appraised.is_empty() {
            lines.push((config::field!(MEMBERS, "appraised"), self.appraised.clone()));
        }
        lines.push((
            config::field!(MEMBERS, "quarantined"),
            self.quarantined.to_string(),
        ));
        MEMBERS.write(
            &lines,
            &format!("{NAMESPACE}/{MEMBER}/{}", self.member.name),
        )
    }
}

/// A node heard announcing the API: its instance's name and where its API
/// is, `<address>:<port>`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Sighting {
    pub name: String,
    pub address: String,
    /// Where it was heard: the network plugin's record, its source.
    pub record: String,
}

/// The nodes heard announcing the API, from the network plugin's records
/// (`id`, spec): those of [`SERVICE_TYPE`] it heard, not its own, one per
/// address they gave.
pub fn sightings(records: &[(String, String)]) -> Vec<Sighting> {
    records
        .iter()
        .flat_map(|(id, spec)| {
            let read = store::Read::of(spec.as_bytes());
            let field = |name: &str| read.get(name).map(str::to_owned);
            let heard = field("type").as_deref() == Some(SERVICE_TYPE)
                && field("announced").as_deref() == Some("false");
            let (name, port) = (field("name"), field("port"));
            let addresses: Vec<String> = read.all("address").map(str::to_owned).collect();
            addresses
                .into_iter()
                .filter(move |_| heard)
                .filter_map(move |address| {
                    Some(Sighting {
                        name: name.clone()?,
                        address: format!("{address}:{}", port.as_ref()?),
                        record: format!("{}/{}/{id}", HEARD.0, HEARD.1),
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// A node heard on the network, as this node appraised it: what it
/// showed, and the Member document that would admit it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub sighting: Sighting,
    pub appraisal: Appraisal,
    /// The attestation key it showed, if its evidence verified.
    pub key: Option<Vec<u8>>,
    pub appraised: String,
}

/// Appraises a node heard on the network, with no key pinned yet: the key
/// it shows is taken as its own, so what's left to judge is the rest, as a
/// member's is. Silence and refutation are as for a member.
pub fn candidate(vouched: &[[u8; 32]], answer: Answer) -> (Appraisal, Option<Vec<u8>>) {
    match answer {
        Answer::Verified(verified) => {
            let key = verified.key.clone();
            (
                appraise(&key, vouched, Answer::Verified(verified)),
                Some(key),
            )
        }
        other => (appraise(&[], vouched, other), None),
    }
}

impl Candidate {
    /// The Member document that admits it, with the key it showed, for a
    /// person to check and sign; none until its evidence verified.
    pub fn document(&self) -> Option<String> {
        use config::yaml::Value::{List, Map, Scalar};
        let key = self.key.as_ref()?;
        let permissions = NEEDS
            .into_iter()
            .map(|grant| Scalar(grant.to_owned()))
            .collect();
        Some(config::record_document(
            MEMBER,
            Map(vec![
                ("name".into(), Scalar(self.sighting.name.clone())),
                ("address".into(), Scalar(self.sighting.address.clone())),
                ("key".into(), Scalar(hex(key))),
                ("permissions".into(), List(permissions)),
            ]),
        ))
    }

    /// Its ID: its key's, so a node heard at several addresses, or under
    /// another name, is one candidate; before its key is known, where it
    /// was heard.
    pub fn id(&self, fingerprint: impl Fn(&[u8]) -> [u8; 32]) -> String {
        match &self.key {
            Some(key) => hex(&fingerprint(key)[..8]),
            None => format!(
                "{}-{}",
                self.sighting.name,
                self.sighting.address.replace([':', '.'], "-")
            ),
        }
    }

    /// Its observed state, `cluster.Candidate.v1.state/<id>`: the tier and
    /// why, where it is, its key and image, and the drafted document, a
    /// `document=` line for each of its lines.
    pub fn state(&self) -> store::Written {
        let mut lines = vec![(
            config::field!(CANDIDATES, "tier"),
            self.appraisal.tier.word().to_owned(),
        )];
        if !self.appraisal.reason.is_empty() {
            lines.push((
                config::field!(CANDIDATES, "reason"),
                self.appraisal.reason.clone(),
            ));
        }
        lines.push((
            config::field!(CANDIDATES, "name"),
            self.sighting.name.clone(),
        ));
        lines.push((
            config::field!(CANDIDATES, "address"),
            self.sighting.address.to_string(),
        ));
        if let Some(key) = &self.key {
            lines.push((config::field!(CANDIDATES, "key"), hex(key)));
        }
        if let Some(image) = self.appraisal.image {
            lines.push((
                config::field!(CANDIDATES, "image"),
                format!("sha256:{}", hex(&image)),
            ));
        }
        if !self.appraised.is_empty() {
            lines.push((
                config::field!(CANDIDATES, "appraised"),
                self.appraised.clone(),
            ));
        }
        // The drafted document, one text, its exact bytes.
        if let Some(document) = self.document() {
            lines.push((config::field!(CANDIDATES, "document"), document));
        }
        CANDIDATES.write(&lines, &self.sighting.record)
    }
}

/// The members `states` (each member's name, and its observed state as
/// published) name that may act on this node, by the certificate each
/// showed (`certificate=` as written there): those affirming and not
/// quarantined, with what their documents let them do, as `permission=`
/// lines say. What api gives another node's session.
pub fn by_certificate(
    states: &std::collections::BTreeMap<String, String>,
) -> std::collections::BTreeMap<String, (String, Vec<String>)> {
    states
        .iter()
        .filter_map(|(name, spec)| {
            let read = store::Read::of(spec.as_bytes());
            if read.get("tier") != Some("affirming") || read.get("quarantined") != Some("false") {
                return None;
            }
            let certificate = read.get("certificate")?.to_owned();
            let permissions = read.all("permission").map(str::to_owned).collect();
            Some((certificate.to_owned(), (name.clone(), permissions)))
        })
        .collect()
}

/// This node's own state, `cluster.Self.v1.state/default`: `key=` its
/// attestation key, and, when a Member document pins that key, `name=` it
/// and its `source`; else `source=kernel`.
pub fn itself(key: &[u8], members: &[Member]) -> store::Written {
    let mut lines = vec![(config::field!(SELVES, "key"), hex(key))];
    for permission in NEEDS {
        lines.push((config::field!(SELVES, "need"), permission.to_string()));
    }
    let source = match members.iter().find(|member| member.key == key) {
        Some(member) => {
            lines.push((config::field!(SELVES, "name"), member.name.clone()));
            format!("{NAMESPACE}/{MEMBER}/{}", member.name)
        }
        None => "kernel".to_owned(),
    };
    // Its last line ends, as it was first published.
    SELVES.write(&lines, &source).ended()
}

/// The members this node may reach now, by their observed `states` (each
/// member's name, and its state as published) and the `documents` that
/// say where each is: those affirming and not quarantined, each with the
/// SHA-256 of the certificate it attested over, which pins every session
/// to it. What the carrier serves a socket for, and holdings fetches from.
pub fn reachable(
    states: &std::collections::BTreeMap<String, String>,
    documents: &[Document],
) -> Vec<store::carry::Member> {
    let pinned: std::collections::BTreeMap<String, [u8; 32]> = by_certificate(states)
        .into_iter()
        .filter_map(|(certificate, (name, _))| {
            let hex = certificate.strip_prefix("sha256:")?;
            let bytes: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
                .collect::<Option<_>>()?;
            Some((name, bytes.try_into().ok()?))
        })
        .collect();
    members(documents)
        .into_iter()
        .filter_map(|member| {
            Some(store::carry::Member {
                certificate: *pinned.get(&member.name)?,
                name: member.name,
                address: member.address,
            })
        })
        .collect()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

/// The cluster's state types, described: what each record says, field by
/// field, for its writers here and the program that claims them.
mod described {
    use config::schema::{
        Described,
        Nature::{self, Fact, Measurement},
        Observed, Shape,
    };

    use super::{CANDIDATE_STATE, MEMBER_STATE, RESULT_STATE, SELF_STATE};

    /// The tiers, as the IETF's attestation results name them.
    const TIER: Shape = Shape::Choice(&["affirming", "warning", "contraindicated", "none"]);

    const fn field(
        name: &'static str,
        shape: Shape,
        nature: Nature,
        description: &'static str,
    ) -> Observed {
        Observed {
            name,
            shape,
            nature,
            description,
        }
    }

    /// A candidate's fields: a node heard on the network, as its appraisal
    /// found it, with the Member document that would admit it.
    pub const CANDIDATE_FIELDS: &[Observed] = &[
        field(
            "tier",
            TIER,
            Fact,
            "affirming, warning, contraindicated or none",
        ),
        field("reason", Shape::Text, Fact, "why, when it isn't affirming"),
        field("name", Shape::Text, Fact, "the name it announced"),
        field(
            "address",
            Shape::Text,
            Fact,
            "where its API was heard: address and port",
        ),
        field(
            "key",
            Shape::Text,
            Fact,
            "the attestation key it showed, once its evidence verified",
        ),
        field("image", Shape::Text, Fact, "the image it attested to"),
        field(
            "appraised",
            Shape::Text,
            Measurement,
            "when it was last appraised",
        ),
        field(
            "document",
            Shape::Text,
            Fact,
            "the Member document that would admit it, for a person to check and sign",
        ),
    ];

    /// A member's fields, as its appraisal found it.
    /// A result's fields.
    pub const RESULT_FIELDS: &[Observed] = &[
        field("member", Shape::Text, Fact, "the member whose result it is"),
        field("envelope", Shape::Text, Fact, "the envelope it's for"),
        field("serial", Shape::Text, Fact, "the serial the member holds"),
        field("header", Shape::Text, Fact, "that serial's header digest"),
        field("content", Shape::Text, Fact, "that serial's content digest"),
        field(
            "phase",
            Shape::Text,
            Fact,
            "where the member is: applied, soaking, ready or failed",
        ),
        field("why", Shape::Text, Fact, "why it failed, if it did"),
        field(
            "since",
            Shape::Text,
            Measurement,
            "when the member reached this phase, by its own clock",
        ),
        field(
            "quote",
            Shape::Text,
            Fact,
            "its TPM's vouch for everything above but since, with quote-r, quote-s and quote-key",
        ),
        field(
            "quote-r",
            Shape::Text,
            Fact,
            "the r half of the vouch's ECDSA signature, in hex",
        ),
        field(
            "quote-s",
            Shape::Text,
            Fact,
            "the s half of the vouch's ECDSA signature, in hex",
        ),
        field(
            "quote-key",
            Shape::Text,
            Fact,
            "the public key the TPM vouched with, in hex: the one the member's document pins",
        ),
    ];

    /// This node's own fields.
    pub const SELF_FIELDS: &[Observed] = &[
        field(
            "key",
            Shape::Text,
            Fact,
            "its attestation key, as it attested to itself",
        ),
        field(
            "name",
            Shape::Text,
            Fact,
            "the member it is: the Member document that pins its key",
        ),
        field(
            "need",
            Shape::List(&Shape::Text),
            Fact,
            "what this node's cluster needs a Member document to grant a member, one a line",
        ),
    ];

    pub const MEMBER_FIELDS: &[Observed] = &[
        field(
            "tier",
            TIER,
            Fact,
            "affirming, warning, contraindicated or none",
        ),
        field("reason", Shape::Text, Fact, "why, when it isn't affirming"),
        field("image", Shape::Text, Fact, "the image it attested to"),
        field(
            "release",
            Shape::Text,
            Fact,
            "the release it runs, when this node's organization stamped its image",
        ),
        field(
            "history",
            Shape::Text,
            Measurement,
            "its history index, which moves with each change",
        ),
        field(
            "appraised",
            Shape::Text,
            Measurement,
            "when it was last appraised",
        ),
        field(
            "quarantined",
            Shape::Bool,
            Fact,
            "whether this node quarantined it",
        ),
        field(
            "certificate",
            Shape::Text,
            Fact,
            "the SHA-256 of the certificate it showed when its quote was bound to the session, while it affirms",
        ),
        field(
            "permission",
            Shape::List(&Shape::Text),
            Fact,
            "a permission its session holds here, one line each: its document's, while it affirms and isn't quarantined",
        ),
    ];

    /// Members, described.
    pub const MEMBERS: Described = Described::new(
        MEMBER_STATE,
        "a member of the node's cluster, as this node last appraised its attestation",
        MEMBER_FIELDS,
    );

    /// Candidates, described.
    pub const CANDIDATES: Described = Described::new(
        CANDIDATE_STATE,
        "a node heard on the network that could join the cluster, as it attested to this one",
        CANDIDATE_FIELDS,
    );

    /// Selves, described.
    pub const SELVES: Described = Described::new(
        SELF_STATE,
        "this node as the cluster knows it: its attestation key, and its name where a Member document pins it",
        SELF_FIELDS,
    );

    /// Results, described.
    pub const RESULTS: Described = Described::new(
        RESULT_STATE,
        "a member's result for an envelope, checked against the key its Member document pins",
        RESULT_FIELDS,
    );
}

pub use described::{CANDIDATES, MEMBERS, RESULTS, SELVES};

/// The cluster namespace, described.
pub const NAMESPACE_DESCRIBED: config::schema::Namespace = config::schema::Namespace::new(
    NAMESPACE,
    "the node's cluster: its members, each attested and appraised, the nodes that could join, and each member's results",
);

/// Whether this node can appraise its members.
pub const APPRAISING_CONDITION: config::schema::Condition = config::schema::Condition::new(
    APPRAISING,
    "this node knows its own key and image and holds its identity, so it can appraise its members",
);

#[cfg(test)]
mod tests;
