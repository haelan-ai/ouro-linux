// SPDX-License-Identifier: MPL-2.0

//! `cli cluster`: members propose, the person signs. Each member
//! publishes the nodes it hears on the network and appraises, as
//! `cluster.Candidate.v1.state/<key fingerprint>` (its tier, why, where it
//! is, its key and image, and the Member document that would admit it,
//! one text). `candidates` lists them; `admit` attests the
//! newcomer itself, a second observation, shows what it runs and asks,
//! then applies the drafted document, signed, to every member and to the
//! newcomer, with the members' own documents, and waits for both sides to
//! affirm each other.

use std::{
    collections::BTreeMap,
    io::{self, Write},
    thread,
    time::{Duration, Instant},
};

use store::{Collection, Key, Record};

use crate::{endpoint::Endpoint, trust};

const NAMESPACE: &str = "cluster";
const CANDIDATE: &str = "cluster.Candidate.v1.state";
const MEMBER: &str = "cluster.Member.v1.configuration";
const MEMBER_STATE: &str = "cluster.Member.v1.state";
const WAIT: Duration = Duration::from_secs(30);
/// How long admit waits for both sides to affirm each other.
const AFFIRM: Duration = Duration::from_secs(120);

/// A candidate, as a member published it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Candidate {
    pub id: String,
    pub tier: String,
    pub reason: String,
    pub name: String,
    pub address: String,
    pub key: String,
    pub image: String,
    /// The drafted Member document, as YAML.
    pub document: String,
}

impl Candidate {
    pub fn read(id: &str, spec: &[u8]) -> Self {
        let mut candidate = Candidate {
            id: id.to_owned(),
            ..Self::default()
        };
        for (name, value) in store::Read::of(spec).fields() {
            match name.as_str() {
                "tier" => candidate.tier = value,
                "reason" => candidate.reason = value,
                "name" => candidate.name = value,
                "address" => candidate.address = value,
                "key" => candidate.key = value,
                "image" => candidate.image = value,
                // The document drafted, one text.
                "document" => candidate.document = value,
                _ => {}
            }
        }

        candidate
    }

    /// Why it can't be admitted, if it can't.
    pub fn refusal(&self) -> Option<String> {
        if self.tier != "affirming" {
            let why = match self.reason.is_empty() {
                true => String::new(),
                false => format!(": {}", self.reason),
            };
            return Some(format!(
                "{} is {}, not affirming{why}: nothing was applied",
                self.name, self.tier
            ));
        }
        if self.document.is_empty() {
            return Some(format!(
                "{} has no drafted document yet: its evidence hasn't verified",
                self.name
            ));
        }
        None
    }
}

/// Whether the key the newcomer showed cli is the one the cluster saw.
pub fn same_key(candidate: &Candidate, attested: &[u8]) -> Result<(), String> {
    match trust::hex(attested) == candidate.key {
        true => Ok(()),
        false => Err(format!(
            "the node at {} shows another key than the cluster saw: nothing was applied",
            candidate.address
        )),
    }
}

/// What admitting applies: to each member, the newcomer's document; to the
/// newcomer, every member's and its own, in one apply.
pub fn documents(candidate: &Candidate, members: &str) -> (String, String) {
    let newcomer = match members.trim().is_empty() {
        true => candidate.document.clone(),
        false => format!(
            "{}---\n{}",
            members.trim_end_matches('\n').to_owned() + "\n",
            candidate.document
        ),
    };
    (candidate.document.clone(), newcomer)
}

/// The candidates the nodes at `endpoints` saw, merged by ID: the first
/// node's view of each wins, the others filling in what it hadn't seen.
fn gather(endpoints: &[Endpoint]) -> Result<BTreeMap<String, (Candidate, Endpoint)>, String> {
    let mut all = BTreeMap::new();
    for endpoint in endpoints {
        let mut node = endpoint
            .connect(Some(WAIT))
            .map_err(|err| err.to_string())?;
        for record in node
            .list(&Collection::of(CANDIDATE))
            .map_err(|err| err.to_string())?
        {
            all.entry(record.key.id.clone()).or_insert_with(|| {
                (
                    Candidate::read(&record.key.id, &record.spec),
                    endpoint.clone(),
                )
            });
        }
    }
    Ok(all)
}

/// `cli cluster candidates`: a line each.
pub fn candidates(endpoints: &[Endpoint]) -> Result<(), String> {
    let all = gather(endpoints)?;
    if all.is_empty() {
        println!("No member has heard a node that isn't one.");
        return Ok(());
    }
    for (id, (candidate, _)) in &all {
        let why = match candidate.tier.as_str() {
            "affirming" => String::new(),
            _ => format!(" ({})", candidate.reason),
        };
        println!(
            "{id}  {}  {}  {}{why}",
            candidate.name, candidate.address, candidate.tier
        );
    }
    Ok(())
}

/// `cli cluster admit ID`.
pub fn admit(
    endpoints: &[Endpoint],
    signer: &platform::pki::Credentials,
    id: &str,
    yes: bool,
    via: &BTreeMap<String, String>,
    permit: &[String],
) -> Result<(), String> {
    for permission in permit {
        platform::pki::valid(permission).map_err(|why| format!("--permit {permission}: {why}"))?;
    }
    let all = gather(endpoints)?;
    // By its ID, or by the name it was heard by, if that names one.
    let named: Vec<&(Candidate, Endpoint)> = all
        .values()
        .filter(|(candidate, _)| candidate.name == id)
        .collect();
    let found = match (all.get(id), named.as_slice()) {
        (Some(found), _) => Some(found.clone()),
        (None, [found]) => Some((*found).clone()),
        (None, []) => None,
        (None, several) => {
            return Err(format!(
                "{id} could be {}: name it by its ID",
                several
                    .iter()
                    .map(|(candidate, _)| candidate.id.as_str())
                    .collect::<Vec<_>>()
                    .join(" or ")
            ));
        }
    };
    let (candidate, source) = found.ok_or_else(|| {
        format!(
            concat!(
                "no member saw a candidate {id}: ",
                env!("CLI"),
                " cluster candidates lists them"
            ),
            id = id
        )
    })?;
    if let Some(why) = candidate.refusal() {
        return Err(why);
    }
    // A second observation, cli's own, at its address.
    let credentials = crate::home::credentials();
    let address = with_port(&candidate.address);
    // Discovery and the eventual apply can reach the same member on
    // different connections. Retain each authenticated destination.
    let mut routes: BTreeMap<_, _> = endpoints
        .iter()
        .filter_map(|endpoint| Some((endpoint.remote()?.0.to_owned(), endpoint.clone())))
        .collect();
    let mut reach = |address: &str| {
        let address = with_port(address);
        let at = via.get(&address).cloned().unwrap_or(address);
        routes
            .entry(at.clone())
            .or_insert_with(|| Endpoint::address(at, credentials.clone()))
            .clone()
    };
    let newcomer = reach(&address);
    let (verified, checks) = trust::verified_checks(&newcomer)?;
    let verified = verified
        .ok_or_else(|| format!("the node at {address} didn't attest: nothing was applied"))?;
    same_key(&candidate, &verified.key)?;
    println!(
        concat!("{} at {address}, as ", env!("CLI"), " sees it itself:"),
        candidate.name,
        address = address
    );
    trust::print_checks(&checks).map_err(|why| format!("{why}: nothing was applied"))?;
    println!("  key {}…  image {}", &candidate.id, candidate.image);

    // The members, as the node the candidate came from has them.
    let mut node = source.connect(Some(WAIT)).map_err(|err| err.to_string())?;
    let records: Vec<Record> = node
        .list(&Collection::of(MEMBER))
        .map_err(|err| err.to_string())?;
    let members_yaml = crate::get::yaml(&records.iter().collect::<Vec<_>>());
    let mut members: Vec<(String, String)> = records
        .iter()
        .map(|record| {
            let text = String::from_utf8_lossy(&record.spec);
            let address = text
                .lines()
                .find_map(|line| line.trim().strip_prefix("address:"))
                .map(|address| with_port(address.trim()))
                .unwrap_or_default();
            (record.key.id.clone(), address)
        })
        .collect();
    // The newcomer's document as the member that heard it drafted it, with
    // what that member's image needs a member to be granted, and what the
    // person grants besides.
    let drafted = permitted(&candidate.document, permit);
    let (mut for_members, mut for_newcomer) = documents(
        &Candidate {
            document: drafted.clone(),
            ..candidate.clone()
        },
        &members_yaml,
    );
    // A node in no cluster yet makes one with the candidate: its own
    // Member document goes to both, as the candidate drafted it on hearing
    // it, or else drafted from its own attestation with what the
    // candidate's image says a member needs.
    if members.is_empty() {
        let (name, address, own) = match heard_as(&source, &newcomer)? {
            Some(heard) => heard,
            None => {
                let (name, address, own) = own_document(&source)?;
                (name, address, needed(&own, &newcomer))
            }
        };
        println!(
            "{name} is in no cluster yet. This makes a cluster of {name} and {}.",
            candidate.name
        );
        for_members = format!("{}---\n{drafted}", permitted(&own, permit));
        for_newcomer = for_members.clone();
        members.push((name, address));
    }
    // Exactly what's signed and applied, before anything is.
    println!("\nApplied, signed, to every member:\n{for_members}");
    if for_newcomer != for_members {
        println!("Applied, signed, to {}:\n{for_newcomer}", candidate.name);
    }
    if !yes
        && !agreed(&format!(
            "Admit {} to the cluster? Type yes: ",
            candidate.name
        ))?
    {
        return Err("not admitted: nothing was applied".to_owned());
    }

    let mut failed = Vec::new();
    for (name, address) in &members {
        let endpoint = reach(address);
        match crate::apply(&endpoint, Some(signer), None, &for_members, false) {
            Ok(()) => println!("  ✓ {name} takes {}", candidate.name),
            Err(why) => failed.push(format!("{name}: {why}")),
        }
    }
    match crate::apply(&newcomer, Some(signer), None, &for_newcomer, false) {
        Ok(()) => println!("  ✓ {} takes the cluster", candidate.name),
        Err(why) => failed.push(format!("{}: {why}", candidate.name)),
    }

    // Each side affirming the other.
    let started = Instant::now();
    let mut waiting: Vec<(String, Endpoint, String)> = members
        .iter()
        .map(|(name, address)| (name.clone(), reach(address), candidate.name.clone()))
        .chain(
            members
                .iter()
                .map(|(name, _)| (candidate.name.clone(), newcomer.clone(), name.clone())),
        )
        .collect();
    while !waiting.is_empty() && started.elapsed() < AFFIRM {
        waiting.retain(|(_, endpoint, other)| !affirms(endpoint, other));
        if !waiting.is_empty() {
            thread::sleep(Duration::from_secs(2));
        }
    }
    for (who, _, other) in &waiting {
        failed.push(format!("{who} doesn't affirm {other} yet"));
    }
    match failed.is_empty() {
        true => {
            println!(
                "{} is a member, and every member affirms it and it them.",
                candidate.name
            );
            Ok(())
        }
        false => Err(format!(
            "not every side took it:\n  {}",
            failed.join("\n  ")
        )),
    }
}

/// `document`, a Member's, granting `permit` too: each added to its
/// `permissions`, once, after what it grants already.
pub fn permitted(document: &str, permit: &[String]) -> String {
    let held: Vec<&str> = document
        .lines()
        .filter_map(|line| line.trim().strip_prefix("- "))
        .collect();
    let added: Vec<&String> = permit
        .iter()
        .filter(|p| !held.contains(&p.as_str()))
        .collect();
    if added.is_empty() {
        return document.to_owned();
    }
    let mut text = document.trim_end_matches('\n').to_owned();
    if !document.lines().any(|line| line.trim() == "permissions:") {
        text.push_str("\n  permissions:");
    }
    for permission in added {
        text.push_str(&format!("\n    - {permission}"));
    }
    text + "\n"
}

/// The node at `source` as the `newcomer` heard it: its name, address and
/// drafted document, from the newcomer's own candidates, if it lists it.
fn heard_as(
    source: &Endpoint,
    newcomer: &Endpoint,
) -> Result<Option<(String, String, String)>, String> {
    let key = source
        .connect(Some(WAIT))
        .map_err(|err| err.to_string())?
        .get(&Key::new(NAMESPACE, "cluster.Self.v1.state", "default"))
        .ok()
        .flatten()
        .and_then(|record| store::Read::of(&record.spec).get("key").map(str::to_owned));
    let Some(key) = key else {
        return Ok(None);
    };
    let Ok(mut node) = newcomer.connect(Some(WAIT)) else {
        return Ok(None);
    };
    Ok(node
        .list(&Collection::of(CANDIDATE))
        .unwrap_or_default()
        .into_iter()
        .map(|record| Candidate::read(&record.key.id, &record.spec))
        .find(|heard| heard.key == key && heard.refusal().is_none())
        .map(|heard| (heard.name, with_port(&heard.address), heard.document)))
}

/// `document` granting what the node at `endpoint` says its cluster needs
/// of a member (`need=` on its `cluster.Self.v1.state`).
fn needed(document: &str, endpoint: &Endpoint) -> String {
    let needs: Vec<String> = endpoint
        .connect(Some(WAIT))
        .ok()
        .and_then(|mut node| {
            node.get(&Key::new(NAMESPACE, "cluster.Self.v1.state", "default"))
                .ok()
                .flatten()
        })
        .map(|record| {
            store::Read::of(&record.spec)
                .all("need")
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    permitted(document, &needs)
}

/// The Member document of the node at `endpoint`, as a candidate's is
/// drafted: its own hostname, the address the others reach it at, and the
/// attestation key it shows now; with its name and address.
fn own_document(endpoint: &Endpoint) -> Result<(String, String, String), String> {
    let Some((address, _)) = endpoint.remote() else {
        return Err(
            "a cluster's first node is reached over the network: name it with --node".to_owned(),
        );
    };
    let (verified, _) = trust::verified_checks(endpoint)?;
    let verified = verified
        .ok_or_else(|| format!("the node at {address} didn't attest: nothing was applied"))?;
    let mut node = endpoint
        .connect(Some(WAIT))
        .map_err(|err| err.to_string())?;
    let name = node
        .get(&Key::only("network.Hostname.v1.state"))
        .ok()
        .flatten()
        .and_then(|record| {
            store::Read::of(&record.spec)
                .get("hostname")
                .map(str::to_owned)
        })
        .ok_or_else(|| format!("the node at {address} gives no hostname to be a member by"))?;
    // Its address as others reach it: a name this computer resolves, such
    // as rosey.local, may be none a node resolves.
    let address = store::tls::resolve(address)
        .ok()
        .and_then(|addresses| addresses.into_iter().find(std::net::SocketAddr::is_ipv4))
        .map_or_else(|| address.to_owned(), |found| found.to_string());
    let document = format!(
        "api:\n  namespace: {NAMESPACE}\n  kind: Member\n  version: v1\nspec:\n  name: {name}\n  address: {address}\n  key: {}\n",
        trust::hex(&verified.key)
    );
    Ok((name, address, document))
}

/// Whether the node at `endpoint` appraises member `other` as affirming.
fn affirms(endpoint: &Endpoint, other: &str) -> bool {
    let Ok(mut node) = endpoint.connect(Some(WAIT)) else {
        return false;
    };
    node.get(&Key::of(MEMBER_STATE, other))
        .ok()
        .flatten()
        .is_some_and(|record| store::Read::of(&record.spec).get("tier") == Some("affirming"))
}

/// `--via`'s ADDRESS=WHERE pairs, each address with its port.
pub fn via(pairs: &[String]) -> Result<BTreeMap<String, String>, String> {
    pairs
        .iter()
        .map(|pair| match pair.split_once('=') {
            Some((address, at)) if !address.is_empty() && !at.is_empty() => {
                Ok((with_port(address), with_port(at)))
            }
            _ => Err(format!("--via {pair}: give ADDRESS=WHERE")),
        })
        .collect()
}

fn with_port(address: &str) -> String {
    match address.contains(':') {
        true => address.to_owned(),
        false => format!("{address}:{}", store::API_PORT),
    }
}

fn agreed(prompt: &str) -> Result<bool, String> {
    print!("{prompt}");
    let _ = io::stdout().flush();
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|err| err.to_string())?;
    Ok(answer.trim() == "yes")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a member publishes for a newcomer, as the cluster plugin
    /// writes it.
    const SEEN: &str = "tier: affirming\nname: spark-04\naddress: 192.168.1.80\nkey: 04ab\nimage: sha256:cd\ndocument: |\n  api:\n    namespace: cluster\n    kind: Member\n    version: v1\n    facet: configuration\n  spec:\n    name: spark-04\n    address: 192.168.1.80\n    key: 04ab\nsource: cluster.Sighting.v1.state/spark-04\n";

    #[test]
    fn admitting_applies_exactly_the_drafted_document() {
        let candidate = Candidate::read("9c41e2a7", SEEN.as_bytes());
        assert_eq!(candidate.refusal(), None);
        assert_eq!(
            candidate.document,
            "api:\n  namespace: cluster\n  kind: Member\n  version: v1\n  facet: configuration\nspec:\n  name: spark-04\n  address: 192.168.1.80\n  key: 04ab\n"
        );
        assert_eq!(
            config::parse(&candidate.document).unwrap()[0].id(),
            "cluster.Member.v1.configuration/spark-04"
        );
        let members = "api:\n  namespace: cluster\n  kind: Member\n  version: v1\n  facet: configuration\nspec:\n  name: spark-01\n  address: 192.168.1.75\n  key: 04cd\n";
        let (for_members, for_newcomer) = documents(&candidate, members);
        assert_eq!(for_members, candidate.document);
        let ids: Vec<String> = config::parse(&for_newcomer)
            .unwrap()
            .iter()
            .map(config::Document::id)
            .collect();
        assert_eq!(
            ids,
            [
                "cluster.Member.v1.configuration/spark-01",
                "cluster.Member.v1.configuration/spark-04"
            ]
        );
    }

    #[test]
    fn another_key_or_a_doubtful_node_is_refused() {
        let candidate = Candidate::read("9c41e2a7", SEEN.as_bytes());
        assert!(same_key(&candidate, &[0x04, 0xab]).is_ok());
        assert_eq!(
            same_key(&candidate, &[0x04, 0xee]).unwrap_err(),
            "the node at 192.168.1.80 shows another key than the cluster saw: nothing was applied"
        );
        let doubtful = Candidate::read(
            "x",
            SEEN.replace(
                "tier: affirming\n",
                "tier: warning\nreason: recovery was used\n",
            )
            .as_bytes(),
        );
        assert!(
            doubtful
                .refusal()
                .unwrap()
                .contains("warning, not affirming: recovery was used")
        );
        let unverified = Candidate::read("x", b"tier: affirming\nname: n\naddress: a\n");
        assert!(
            unverified
                .refusal()
                .unwrap()
                .contains("no drafted document")
        );
    }

    #[test]
    fn via_reaches_each_address_where_it_says_with_ports() {
        let via = via(&["192.168.77.1=127.0.0.1:61001".to_owned()]).unwrap();
        assert_eq!(
            via.get("192.168.77.1:50000").map(String::as_str),
            Some("127.0.0.1:61001")
        );
        assert!(super::via(&["192.168.77.1".to_owned()]).is_err());
        assert!(super::via(&["=127.0.0.1:1".to_owned()]).is_err());
    }

    #[test]
    fn a_permit_is_granted_once_after_what_a_draft_grants() {
        let drafted = "api:\n  namespace: cluster\n  kind: Member\n  version: v1\n  facet: configuration\nspec:\n  name: rosey\n  address: 192.168.1.109:50000\n  key: 04ab\n  permissions:\n    - x:config.Envelope\n";
        let permits = |list: &[&str]| list.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
        let granted = permitted(
            drafted,
            &permits(&["r:inference.File", "x:config.Envelope"]),
        );
        assert_eq!(
            granted,
            format!("{drafted}    - r:inference.File\n"),
            "added once, after the draft's"
        );
        assert_eq!(permitted(drafted, &[]), drafted);
        // A draft granting nothing gets the list.
        let bare = "spec:\n  name: a\n  key: 04ab\n";
        assert_eq!(
            permitted(bare, &permits(&["r:inference.File"])),
            "spec:\n  name: a\n  key: 04ab\n  permissions:\n    - r:inference.File\n"
        );
        // Still a document that parses.
        config::parse(&granted).unwrap();
    }
}

/// A candidate's record read as it was, pinned before the readers went
/// through the store's reading.
#[cfg(test)]
mod read_pins {
    #[test]
    fn a_candidate_reads_as_it_did() {
        let spec = b"tier: affirming\nreason:\nname: b\naddress: 10.0.0.2:50000\nkey: ab12\nimage: cd34\ndocument: |\n  api:\n    kind: Member\nsource: network.Service.v1.state/b._node._tcp\n";
        let candidate = super::Candidate::read("b", spec);
        assert_eq!(
            (
                candidate.tier.as_str(),
                candidate.name.as_str(),
                candidate.address.as_str(),
                candidate.key.as_str(),
                candidate.image.as_str(),
                candidate.document.as_str(),
            ),
            (
                "affirming",
                "b",
                "10.0.0.2:50000",
                "ab12",
                "cd34",
                "api:\n  kind: Member\n"
            )
        );
    }
}
