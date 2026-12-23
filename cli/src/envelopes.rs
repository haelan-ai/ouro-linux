// SPDX-License-Identifier: MPL-2.0

//! `cli apply <name>` for an envelope, `~/.cli/envelopes/<name>`: its
//! audience resolved now to the member names its header lists, from the
//! signed `cluster.Member.v1.configuration` documents the connected node holds; its
//! serial one above the newest any member holds for the name
//! (`config.Envelope.v1.state`), following those headers; the audience,
//! waves and soak shown; then its header signed by the organization's config
//! signer, once the person agrees, and sent with its content to a member
//! it lists, which passes it on (the cluster's courier). With `--output`
//! the signed envelope is written out instead of sent.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use ::envelope::{Digest, Header};
use host::envelope::{self, Envelope};
use store::{Collection, Key};

use crate::endpoint::Endpoint;

/// How long each read may take.
const WAIT: Duration = Duration::from_secs(30);

/// The folder envelopes are kept in.
pub fn folder() -> PathBuf {
    crate::home::home().join("envelopes")
}

/// The file of envelope `name`, if there's one: `<name>`, or `<name>.yaml`.
pub fn file(name: &str) -> Option<PathBuf> {
    let dir = folder();
    [dir.join(name), dir.join(format!("{name}.yaml"))]
        .into_iter()
        .find(|path| path.is_file())
}

/// The envelopes kept, by name.
pub fn names() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_file())
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            Some(name.strip_suffix(".yaml").unwrap_or(&name).to_owned())
        })
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();
    names
}

/// A member of the cluster, as the signed documents name it.
struct Member {
    name: String,
    address: String,
    key: Vec<u8>,
}

/// Sends envelope `name` from `path` through `endpoint`, signed by
/// `signer`, once the person agrees (or at once, `yes`); or writes it to
/// `output`.
pub fn apply(
    endpoint: &Endpoint,
    signer: &platform::pki::Credentials,
    name: &str,
    path: &Path,
    output: Option<&Path>,
    yes: bool,
    via: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let envelope =
        Envelope::parse(name, &text).map_err(|why| format!("{}: {why}", path.display()))?;
    let mut node = endpoint
        .connect(Some(WAIT))
        .map_err(|err| err.to_string())?;
    // Each member where this computer reaches it: at its document's
    // address, or where `via` says, as through a port forward.
    let mut members = members(&mut node)?;
    for member in &mut members {
        if let Some(at) = via.get(&member.address) {
            member.address = at.clone();
        }
    }
    let members = members;
    let find = |wanted: &str| {
        members
            .iter()
            .find(|member| member.name == wanted)
            .ok_or_else(|| {
                let known: Vec<&str> = members.iter().map(|member| member.name.as_str()).collect();
                format!(
                    "{wanted} isn't a member: the cluster's are {}",
                    if known.is_empty() {
                        "none yet".to_owned()
                    } else {
                        known.join(", ")
                    }
                )
            })
    };
    let keyed = |member: &Member| (member.name.clone(), member.key.clone());
    let named: Option<Vec<(String, Vec<u8>)>> = match &envelope.audience.members {
        None => None,
        Some(names) => Some(
            names
                .iter()
                .map(|name| find(name).map(keyed))
                .collect::<Result<_, _>>()?,
        ),
    };
    let except: Vec<(String, Vec<u8>)> = envelope
        .audience
        .except
        .iter()
        .map(|name| find(name).map(keyed))
        .collect::<Result<_, _>>()?;
    let mut reached: Vec<(String, Vec<u8>)> = match &named {
        Some(named) => named.clone(),
        None => members.iter().map(keyed).collect(),
    }
    .into_iter()
    .filter(|(name, _)| !except.iter().any(|(left, _)| left == name))
    .collect();
    // `where:` is checked now, on each member, so the audience is named by
    // key when it's signed (decision 30): a member that joins later isn't
    // in it. Only `members: all` alone stays every member.
    let mut left_out: Vec<String> = except
        .iter()
        .map(|(name, _)| format!("{name} is left out"))
        .collect();
    let facts = &envelope.audience.facts;
    // A selected peer may be reached several times as we inspect facts,
    // compare heads, then deliver. Keep a single selection per route.
    let routes = endpoint.remote().map(|(address, file)| {
        members
            .iter()
            .map(|member| {
                let target = if member.address == address {
                    endpoint.clone()
                } else {
                    Endpoint::address(member.address.clone(), file.to_owned())
                };
                (member.address.clone(), target)
            })
            .collect::<BTreeMap<_, _>>()
    });
    if !facts.is_empty()
        && let Some(routes) = &routes
    {
        reached.retain(|(name, _)| {
            let Some(member) = members.iter().find(|member| &member.name == name) else {
                return false;
            };
            let at = &routes[&member.address];
            match unmet(at, facts) {
                Ok(None) => true,
                Ok(Some(why)) => {
                    left_out.push(format!("{name} is left out: {why}"));
                    false
                }
                Err(why) => {
                    left_out.push(format!("{name} is left out: it couldn't be asked ({why})"));
                    false
                }
            }
        });
    }
    // Named by key unless it's every member, now and later.
    let resolved: Option<Vec<(String, Vec<u8>)>> = match named.is_none() && facts.is_empty() {
        true => None,
        false => Some(reached.clone()),
    };
    // An upgrade names its members itself: each it covers, and the release
    // it boots, checked against the board it runs now.
    let mut content = envelope.documents.clone();
    let (reached, resolved) = match envelope.upgrade.is_empty() {
        true => (reached, resolved),
        false => {
            let routes = routes.as_ref().ok_or(
                "an upgrade reads each member's booted release: reach the node over the network",
            )?;
            let (covered, document, notes) = upgrade(&members, routes, &envelope.upgrade)?;
            left_out.extend(notes);
            content = document;
            (covered.clone(), Some(covered))
        }
    };
    // The newest serial any member holds for the name, and the headers it
    // follows: one, or two or more where members hold forks.
    let mut held: Option<u64> = None;
    let mut parents: Vec<Digest> = Vec::new();
    let mut heads = vec![
        node.get(&Key::of("config.Envelope.v1.state", name))
            .map_err(|err| err.to_string())?,
    ];
    if let Some(routes) = &routes {
        for member in &members {
            let at = &routes[&member.address];
            if let Ok(mut client) = at.connect(Some(WAIT)) {
                heads.push(
                    client
                        .get(&Key::of("config.Envelope.v1.state", name))
                        .ok()
                        .flatten(),
                );
            }
        }
    }
    for head in heads.into_iter().flatten() {
        let read = store::Read::of(&head.spec);
        let field = |field: &str| read.get(field).map(str::to_owned);
        let (Some(serial), Some(header)) = (
            field("serial").and_then(|serial| serial.parse::<u64>().ok()),
            field("header").and_then(|header| Digest::parse(&header)),
        ) else {
            continue;
        };
        if held.is_none_or(|held| serial > held) {
            held = Some(serial);
            parents.clear();
        }
        if held == Some(serial) && !parents.contains(&header) {
            parents.push(header);
        }
    }
    let serial = held.unwrap_or(0) + 1;
    let signer_name = platform::release::der(&signer.certificate)
        .and_then(|der| platform::pki::name(&der))
        .ok_or("the signer's certificate names no one")?;
    let listed: Option<Vec<String>> = resolved
        .as_ref()
        .map(|resolved| resolved.iter().map(|(name, _)| name.clone()).collect());
    let header = Header {
        name: name.to_owned(),
        serial,
        parents,
        members: listed,
        except: match resolved {
            Some(_) => Vec::new(),
            None => except.iter().map(|(name, _)| name.clone()).collect(),
        },
        content: Digest::of(content.as_bytes()),
        waves: envelope.waves.size,
        soak: envelope.waves.soak.clone(),
        signer: signer_name.clone(),
    };
    let text = header.encode();

    // What it is, who it reaches and in what order, before it's signed.
    println!(
        "envelope {name}, serial {serial} ({})",
        match held {
            Some(held) => format!("the fleet holds {held}"),
            None => "new".to_owned(),
        }
    );
    let ids: Vec<String> = config::parse(&content)?
        .iter()
        .map(config::Document::id)
        .collect();
    println!("  documents  {}", ids.join("  "));
    let names: Vec<String> = reached.iter().map(|(name, _)| name.clone()).collect();
    println!(
        "  audience   {}",
        if names.is_empty() {
            "no member yet".to_owned()
        } else {
            names.join("  ")
        }
    );
    for line in &left_out {
        println!("             {line}");
    }
    let waves = envelope::waves(header.content, &names, header.waves);
    match header.waves {
        None => println!("  waves      every member at once, {} soak", header.soak),
        Some(size) => {
            println!(
                "  waves      {size} member{} at a time, each holding {} before the next",
                if size == 1 { "" } else { "s" },
                header.soak
            );
            for (n, wave) in waves.iter().enumerate() {
                println!("             {}  {}", n + 1, wave.join("  "));
            }
        }
    }
    if !yes && !agreed(&format!("sign with signer {signer_name}? [y/N] "))? {
        return Err("not signed: nothing was sent".to_owned());
    }
    let signature = host::sign::ecdsa(&signer.key, text.as_bytes())?;
    let short = header.digest().to_string();
    let short = format!("{}…{}", &short[..4], &short[short.len() - 4..]);

    if let Some(output) = output {
        let hex: String = signature.iter().map(|byte| format!("{byte:02x}")).collect();
        let signed = format!(
            "=== header\n{text}=== content\n{content}=== signature\n{hex}\n=== certificate\n{}",
            signer.certificate
        );
        fs::write(output, signed).map_err(|err| format!("{}: {err}", output.display()))?;
        println!("signed {short} and written to {}", output.display());
        return Ok(());
    }

    // To a member it lists, which passes it on: the one reached, or else
    // the first in its order. A node it doesn't list gets the header
    // alone, which carries nothing on.
    let here = endpoint
        .remote()
        .and_then(|(address, _)| members.iter().find(|member| member.address == address));
    let lists = |member: &str| header.lists(member) && !header.except.iter().any(|m| m == member);
    let to = match here {
        Some(here) if lists(&here.name) => here,
        _ => {
            let first = waves
                .iter()
                .flatten()
                .find_map(|name| members.iter().find(|member| &member.name == name))
                .ok_or("the envelope lists no member to send it to: nothing was sent")?;
            println!(
                "  sent to    {}, a member it lists{}",
                first.name,
                here.map_or(String::new(), |here| format!(" ({} isn't one)", here.name))
            );
            first
        }
    };
    drop(node);
    let target = routes
        .as_ref()
        .map_or(endpoint, |routes| &routes[&to.address]);
    let mut client = target.connect(Some(WAIT)).map_err(|err| err.to_string())?;
    let (taken, verdicts) = client
        .apply_envelope(&text, &content, &signature, &signer.certificate)
        .map_err(|err| err.to_string())?;
    // A member behind others in the waves keeps the envelope, passes it on
    // to the members ahead, and applies it in its own wave: not taken yet,
    // but sent. Its record says so.
    let waiting = if taken {
        None
    } else {
        client
            .get(&Key::of("config.Envelope.v1.state", name))
            .ok()
            .flatten()
            .and_then(|record| kept(&String::from_utf8_lossy(&record.spec), &header.digest()))
    };
    if let Some(ahead) = waiting {
        println!(
            "signed {short} and sent to {}, which keeps it for its wave ({ahead}); the members pass it on, a wave at a time",
            to.name
        );
        println!(
            "  where it stands: {} get config.Envelope.v1.state/{name} --node <member>, and cluster.Result.v1.state",
            host::NAME
        );
        return Ok(());
    }
    if !taken {
        let why: Vec<String> = verdicts
            .into_iter()
            .filter_map(|verdict| verdict.rejection)
            .collect();
        return Err(format!(
            "{} refused envelope {name}, serial {serial}: {}",
            to.name,
            why.join("; ")
        ));
    }
    println!(
        "signed {short} and sent to {}; the members pass it on, a wave at a time",
        to.name
    );
    println!(
        "  where it stands: {} get config.Envelope.v1.state/{name} --node <member>, and cluster.Result.v1.state",
        host::NAME
    );
    Ok(())
}

/// Whether a member's envelope record (`config.Envelope.v1.state`) keeps
/// the envelope `header` for its wave, and if so what's ahead of it.
fn kept(spec: &str, header: &Digest) -> Option<String> {
    let read = store::Read::of(spec.as_bytes());
    let field = |field: &str| read.get(field);
    (field("phase") == Some("waiting")
        && field("target-header").and_then(Digest::parse).as_ref() == Some(header))
    .then(|| field("why").unwrap_or("members ahead of it").to_owned())
}

/// An upgrade, resolved: the members it covers, each by name and key; its
/// document; and notes to show.
type Plan = (Vec<(String, Vec<u8>)>, String, Vec<String>);

/// What an upgrade envelope does: the members its entries cover, by name,
/// or else by the board they booted (`boot.Release.v1.state/booted`,
/// `image=`), each with the release its entry names, as the organization
/// filed it, which must be for that board; its document, `boot.Upgrade.v1.action`
/// with a `releases:` line for each, `<member>=sha256:<release hash>`
/// sorted by member; and notes to show. Members no entry covers are left
/// alone.
fn upgrade(
    members: &[Member],
    routes: &BTreeMap<String, Endpoint>,
    entries: &[envelope::Upgrade],
) -> Result<Plan, String> {
    use envelope::Members;
    let field = |text: &str, name: &str| {
        store::Read::of(text.as_bytes())
            .get(name)
            .map(str::to_owned)
    };
    let mut covered = Vec::new();
    let mut lines = Vec::new();
    let mut notes = Vec::new();
    // Each release named, by what the entry says: its file, image (board),
    // hash and name.
    let mut releases: Vec<(String, (PathBuf, String, String, String))> = Vec::new();
    for entry in entries {
        let file = crate::home::release(Path::new(&entry.release));
        if !file.exists() {
            return Err(format!(
                "upgrade: {} is no release the organization filed: {} release stamp files one",
                entry.release,
                host::NAME
            ));
        }
        let release = host::stamp::read_release(&file)?;
        let manifest =
            platform::release::Manifest::read(&String::from_utf8_lossy(&release.manifest))
                .map_err(|why| format!("{}: {why}", file.display()))?;
        let image = manifest
            .images
            .first()
            .ok_or_else(|| format!("{}: its manifest names no image", file.display()))?;
        releases.push((
            entry.release.clone(),
            (
                file.clone(),
                image.name.clone(),
                format!("sha256:{}", platform::release::hex(&image.hash)),
                manifest.release.clone(),
            ),
        ));
    }
    let named = |release: &str| {
        releases
            .iter()
            .find(|(given, _)| given == release)
            .map(|(_, found)| found.clone())
    };
    let mut held: Vec<(String, String)> = Vec::new();
    for member in members {
        let at = &routes[&member.address];
        let mut client = at.connect(Some(WAIT)).ok();
        let read = |client: &mut Option<store::client::Client>, r#type: &str, id: &str| {
            client
                .as_mut()?
                .get(&Key::new("boot", r#type, id))
                .ok()
                .flatten()
                .map(|record| String::from_utf8_lossy(&record.spec).into_owned())
        };
        let booted = read(&mut client, "boot.Release.v1.state", "booted");
        let staged = read(&mut client, "boot.Staged.v1.state", "default");
        let board = booted.as_deref().and_then(|text| field(text, "image"));
        // What it holds already, for the warning below.
        if let Some(staged) = staged.as_deref().and_then(|text| field(text, "image")) {
            held.push((member.name.clone(), staged));
        }
        if let Some(release) = booted.as_deref().and_then(|text| field(text, "release")) {
            held.push((member.name.clone(), release));
        }
        let by_name = entries
            .iter()
            .find(|entry| entry.members == Members::Named(member.name.clone()));
        let by_board = board.as_ref().and_then(|board| {
            entries
                .iter()
                .find(|entry| entry.members == Members::Board(board.clone()))
        });
        let Some(entry) = by_name.or(by_board) else {
            continue;
        };
        let Some(board) = board else {
            return Err(format!(
                "{} runs no release it can say the board of (boot.Release.v1.state/booted): nothing was signed",
                member.name
            ));
        };
        let (_, image, hash, name) = named(&entry.release).unwrap_or_default();
        if image != board {
            return Err(format!(
                "{} is a {board}, and {} is a release for {image}: nothing was signed",
                member.name, entry.release
            ));
        }
        notes.push(format!(
            "{} boots {name} ({})",
            member.name,
            &hash[..15.min(hash.len())]
        ));
        lines.push(format!("{}={hash}", member.name));
        covered.push((member.name.clone(), member.key.clone()));
    }
    if covered.is_empty() {
        return Err("the upgrade covers no member: nothing was signed".to_owned());
    }
    // A release no member holds can't be fetched from one: stage it once,
    // on any member, and the rest fetch it from there.
    for (given, (file, _, hash, name)) in &releases {
        if !held.iter().any(|(_, holds)| holds == hash || holds == name) {
            notes.push(format!(
                "warning: no member holds {given} yet; stage it on one first: {} stage {} --node <member>",
                host::NAME,
                file.display()
            ));
        }
    }
    lines.sort();
    let mut document =
        "api:\n  namespace: boot\n  kind: Upgrade\n  version: v1\n  facet: action\nspec:\n  releases:\n".to_owned();
    for line in &lines {
        document.push_str(&format!("    - {line}\n"));
    }
    Ok((covered, document, notes))
}

/// The cluster's members, from the `cluster.Member.v1.configuration` documents the
/// node holds, which only signed config admits.
fn members(node: &mut store::client::Client) -> Result<Vec<Member>, String> {
    let records = node
        .list(&Collection::of("cluster.Member.v1.configuration"))
        .map_err(|err| err.to_string())?;
    let mut members = Vec::new();
    for record in records {
        let text = String::from_utf8_lossy(&record.spec);
        let Some((_, spec)) = config::yaml::parse(&text)
            .ok()
            .and_then(|documents| documents.into_iter().next())
        else {
            continue;
        };
        let field = |name: &str| spec.get(name).and_then(config::yaml::Value::as_str);
        let (Some(address), Some(key)) = (field("address"), field("key")) else {
            continue;
        };
        let key = (0..key.len() / 2)
            .map(|at| u8::from_str_radix(&key[at * 2..at * 2 + 2], 16))
            .collect::<Result<Vec<u8>, _>>()
            .map_err(|_| format!("{}: its key isn't hex", record.key.id))?;
        let address = match address.contains(':') {
            true => address.to_owned(),
            false => format!("{address}:{}", store::API_PORT),
        };
        members.push(Member {
            name: field("name").unwrap_or(&record.key.id).to_owned(),
            address,
            key,
        });
    }
    members.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(members)
}

/// Why the node at `endpoint` isn't picked by `facts`, if it isn't: the
/// first it doesn't publish as asked, a field of that name in any of its
/// observed records.
fn unmet(endpoint: &Endpoint, facts: &[(String, String)]) -> Result<Option<String>, String> {
    if facts.is_empty() {
        return Ok(None);
    }
    let published = published(endpoint)?;
    for (fact, value) in facts {
        let held: Vec<&str> = published
            .iter()
            .filter(|(name, _)| name == fact)
            .map(|(_, held)| held.as_str())
            .collect();
        if !held.contains(&value.as_str()) {
            return Ok(Some(match held.first() {
                Some(other) => format!("{fact} is {other}"),
                None => format!("it publishes no {fact}"),
            }));
        }
    }
    Ok(None)
}

/// Every named value of every observed record the node at `endpoint`
/// holds, a list's items each.
fn published(endpoint: &Endpoint) -> Result<Vec<(String, String)>, String> {
    let node = endpoint
        .connect(Some(WAIT))
        .map_err(|err| err.to_string())?;
    let mut watch = node.watch_all().map_err(|err| err.to_string())?;
    let records = match watch.next_event().map_err(|err| err.to_string())? {
        store::Event::Snapshot(records) => records,
        other => return Err(format!("the store began with {other:?}, not a snapshot")),
    };
    Ok(selection_fields(&records))
}

/// A node selector uses the same observations as a wait or an expression.
/// A stored history entry cannot select a node by repeating an old value.
fn selection_fields(records: &[store::Record]) -> Vec<(String, String)> {
    store::telemetry::select(records, |o| o.input)
        .flat_map(|record| store::Read::of(&record.spec).fields())
        .collect()
}

fn agreed(prompt: &str) -> Result<bool, String> {
    print!("{prompt}");
    let _ = io::stdout().flush();
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|err| err.to_string())?;
    Ok(matches!(answer.trim(), "y" | "yes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selector_needs_a_current_observation_in_the_same_namespace() {
        let record = |ns: &str, ty: &str, body: &str| store::Record {
            key: Key::new(ns, ty, "default"),
            phase: store::Phase::Active,
            spec: body.as_bytes().to_vec(),
            version: 1,
            finalizers: vec![],
        };
        for facet in ["", ".result", ".state", ".telemetry"] {
            let ty = format!("lab.remote.Gauge.v2{facet}");
            let schema = format!("{ty}.schema");
            let value = record("lab.remote", &ty, "region: west\n");
            let expected = vec![("region".to_owned(), "west".to_owned())];
            let state = "class: state\nmark: no\n";
            let publication = record("lab.remote", &schema, state);
            let sibling = record("lab", &ty, "region: east\n");
            assert_eq!(
                selection_fields(&[value.clone(), sibling, publication]),
                expected
            );
            assert!(selection_fields(std::slice::from_ref(&value)).is_empty());
            for other in [
                "class: state\nreference: no\n",
                "class: intent\n",
                "class: secret\n",
                "class: state\nclass: secret\n",
            ] {
                let publication = record("lab.remote", &schema, other);
                assert!(selection_fields(&[publication, value.clone()]).is_empty());
            }
        }
    }

    #[test]
    fn a_member_behind_others_keeps_the_envelope_for_its_wave() {
        let header = Digest::of(b"header");
        let other = Digest::of(b"another header");
        let record = |phase: &str, target: &Digest| {
            format!(
                "serial: 0\nphase: {phase}\nwhy: \"ahead of it: node-b\"\ntarget-serial: 1\ntarget-header: {target}\n"
            )
        };
        assert_eq!(
            kept(&record("waiting", &header), &header).as_deref(),
            Some("ahead of it: node-b")
        );
        // Another envelope waiting, or this one refused, isn't this one kept.
        assert_eq!(kept(&record("waiting", &other), &header), None);
        assert_eq!(kept(&record("refused", &header), &header), None);
        assert_eq!(kept("", &header), None);
    }
}
