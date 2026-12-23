// SPDX-License-Identifier: MPL-2.0

//! Exercise concurrent clients, address changes and network access
//! limits.

use super::expectations::{ON_A_STEPS, REPLAYED_STEPS};
use crate::image::Image;
use crate::interactive::tell_monitor;
use crate::scenarios::{AFTER_BOOT, boot_machine, missing, over_apid};
use crate::{Result, ceremony, credentials, work};
use lab::{has, holds, value, wait_until};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

/// Stress: on a live node, eight clients apply the network's config at
/// once, each its own hostname, over and over, while another edits from a
/// read that's gone stale. Every apply lands whole or is refused with a
/// reason, nothing fails in transport, and after it the node is reachable
/// and its hostname is whichever whole apply came last.
pub(super) fn stress(disk: &Path) -> Result {
    let console = boot_machine(disk, |line, port| {
        if line.starts_with("reboot: the hostname is") {
            stressed(port)?;
            tell_monitor(disk, &["quit"])?;
        }
        Ok(())
    })?;
    missing("stress", &ON_A_STEPS, &console)?;
    println!(
        "xtask: eight clients applied at once, with stale edits racing them: every apply \
         landed whole or was refused with a reason, and the node stayed reachable"
    );
    Ok(())
}

/// How many clients `stress` runs at once, and how many applies each.
const STRESS_CLIENTS: usize = 8;
const STRESS_APPLIES: usize = 10;

/// `stress`'s applies and checks, over the API at `port`.
fn stressed(port: u16) -> std::result::Result<(), String> {
    let mut reader = over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string())?;
    let settings = reader
        .config(Some("network"))
        .map_err(|err| format!("reading the config through api: {err}"))?;
    // The network's config as read, with a Hostname of the client's own.
    let with_hostname = |name: &str| {
        let mut documents: Vec<&str> = settings
            .split("---\n")
            .filter(|document| !document.trim().is_empty() && !document.contains("kind: Hostname"))
            .collect();
        let hostname = format!(
            "api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\nspec:\n  hostname: {name}\n"
        );
        documents.push(&hostname);
        documents.join("---\n")
    };
    let names: Vec<String> = (0..STRESS_CLIENTS).map(|n| format!("stress-{n}")).collect();
    thread::scope(|scope| {
        let clients: Vec<_> = names
            .iter()
            .map(|name| {
                let text = with_hostname(name);
                scope.spawn(move || -> std::result::Result<(), String> {
                    let mut client =
                        over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string())?;
                    for _ in 0..STRESS_APPLIES {
                        match client.apply(&text) {
                            Ok((true, _)) => {}
                            Ok((false, verdicts))
                                if verdicts.iter().any(|v| v.rejection.is_some()) => {}
                            other => return Err(format!("{name}'s apply got {other:?}")),
                        }
                    }
                    Ok(())
                })
            })
            .collect();
        let stale = scope.spawn(|| -> std::result::Result<(), String> {
            let mut client = over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string())?;
            let text = with_hostname("stale");
            for _ in 0..STRESS_APPLIES {
                match client.apply_with_parent(&text, Some("network"), &settings) {
                    Ok((_, verdicts))
                        if verdicts.iter().all(|v| {
                            v.rejection.as_deref().is_none_or(|why| {
                                why.starts_with("this apply was made against an older config")
                            })
                        }) => {}
                    other => return Err(format!("a stale edit got {other:?}")),
                }
            }
            Ok(())
        });
        for client in clients {
            client
                .join()
                .unwrap_or_else(|_| Err("a client's thread panicked".to_owned()))?;
        }
        stale
            .join()
            .unwrap_or_else(|_| Err("the stale client's thread panicked".to_owned()))
    })?;
    // One whole apply stands: the links as they were, and one Hostname,
    // whose name the node took.
    let after = reader
        .config(Some("network"))
        .map_err(|err| format!("reading the config through api: {err}"))?;
    let hostname = after
        .lines()
        .find_map(|line| line.trim().strip_prefix("hostname: "))
        .ok_or_else(|| format!("the config after the stress has no Hostname: {after:?}"))?
        .to_owned();
    if !names.contains(&hostname) && hostname != "stale" {
        return Err(format!(
            "the config after the stress names hostname {hostname}"
        ));
    }
    if after.matches("kind: Link").count() != settings.matches("kind: Link").count() {
        return Err(format!(
            "the links didn't come through the stress whole: {after:?}"
        ));
    }
    wait_until(
        "the node to take the hostname that stood",
        Duration::from_secs(30),
        || {
            let state = reader
                .get(&store::Key::only("network.Hostname.v1.state"))
                .map_err(|err| err.to_string())?
                .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
                .unwrap_or_default();
            let online = reader
                .conditions(Some("network"))
                .map_err(|err| err.to_string())?
                .iter()
                .any(|c| c.name == "online" && c.status);
            Ok(online && has(&state, "hostname", &hostname))
        },
    )
}

/// Lease replay: a saved config whose Resolver reads the DHCP lease, which
/// that same config asks for, comes back at boot: held until the lease is
/// there, then applied, rather than refused, which would leave the node
/// with no network config.
pub(super) fn lease_replay(disk: &Path) -> Result {
    const SEARCH: &str = "lease.lan.test";
    let console = boot_machine(disk, |line, port| {
        if line.starts_with("reboot: the hostname is") {
            let mut client = over_apid(port, Some(AFTER_BOOT))?;
            let settings = client
                .config(Some("network"))
                .map_err(|err| format!("reading the config through api: {err}"))?;
            let mut documents: Vec<&str> = settings
                .split("---\n")
                .filter(|document| {
                    !document.trim().is_empty() && !document.contains("kind: Resolver")
                })
                .collect();
            let resolver = "api:\n  namespace: network\n  kind: Resolver\n  version: v1\n  facet: configuration\nspec:\n  search:\n    - lease.${network.Lease.v1.state/eth0#domain}\n";
            documents.push(resolver);
            match client.apply(&documents.join("---\n")) {
                Ok((true, _)) => {}
                other => {
                    return Err(
                        format!("applying a Resolver that reads the lease got {other:?}").into(),
                    );
                }
            }
            wait_resolved(&mut client, SEARCH, "the Resolver to read the lease")?;
            client
                .reboot()
                .map_err(|err| format!("rebooting over api: {err}"))?;
        }
        Ok(())
    })?;
    missing("lease-replay's first", &REPLAYED_STEPS, &console)?;
    let console = boot_machine(disk, |line, port| {
        if line.starts_with("reboot: the hostname is") {
            let mut client = over_apid(port, Some(AFTER_BOOT))?;
            wait_resolved(
                &mut client,
                SEARCH,
                "the saved Resolver to read the lease again",
            )?;
            tell_monitor(disk, &["quit"])?;
        }
        Ok(())
    })?;
    missing("lease-replay's second", &ON_A_STEPS, &console)?;
    println!(
        "xtask: a saved Resolver that reads the lease came back after the reboot, held until \
         the lease was there, then applied"
    );
    Ok(())
}

/// Whether the node's resolver searches `domain`, from the Resolver
/// document, with every document expanded; and what the resolver's state
/// and config's conditions are, to say when it isn't.
fn resolved_as(
    client: &mut store::client::Client,
    domain: &str,
) -> std::result::Result<(bool, String), String> {
    let state = client
        .get(&store::Key::only("network.Resolver.v1.state"))
        .map_err(|err| err.to_string())?
        .map(|r| String::from_utf8_lossy(&r.spec).into_owned())
        .unwrap_or_default();
    let conditions = client
        .conditions(Some("config"))
        .map_err(|err| err.to_string())?;
    let expanded = conditions.iter().any(|c| c.name == "expanded" && c.status);
    // The domain is the document's, `lease.` and the lease's own: the
    // lease alone gives `lan.test`. Its source is the lease the
    // expression read.
    let done = expanded && has(&state, "search", domain);
    let said: Vec<String> = conditions
        .iter()
        .map(|c| format!("config/{} {} ({})", c.name, c.status, c.reason))
        .collect();
    Ok((
        done,
        format!("Resolver state {state:?}; {}", said.join("; ")),
    ))
}

/// Waits for the node's resolver to search `domain` from the Resolver
/// document, saying what it had if it doesn't in time.
fn wait_resolved(
    client: &mut store::client::Client,
    domain: &str,
    what: &str,
) -> std::result::Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let (done, had) = resolved_as(client, domain)?;
        if done {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!("waited 30s for {what}: {had}"));
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// Penetration: the node's door, tried from outside the way an attacker
/// would, over and above first-boot's boundary checks. A client the access
/// CA let in with one permission is refused every call another permission
/// guards, by that permission's name; a signer another organization's
/// ceremony issued is refused; an apply of 8 MiB and an upgrade that says
/// it's a terabyte are refused, and the node keeps answering; and an
/// attestation is no good for any nonce but its own.
pub(super) fn penetration(disk: &Path) -> Result {
    let console = boot_machine(disk, |line, port| {
        if line.starts_with("reboot: the hostname is") {
            penetrated(port)?;
            tell_monitor(disk, &["quit"])?;
        }
        Ok(())
    })?;
    missing("penetration", &ON_A_STEPS, &console)?;
    println!(
        "xtask: every permission was refused what it doesn't grant, a foreign signer was \
         refused, an oversized apply and a lying upgrade were refused with the node still \
         answering, and a replayed attestation was refused"
    );
    Ok(())
}

/// The penetration scenario's attempts, over the API at `port`.
/// A signed apply replayed: captured as the node keeps it (its documents,
/// parent, namespace, signature and signer, in config.Applied.v1.state), the
/// config moved on by another, then sent again as it was: refused, as
/// made against an older config.
fn replayed_apply(port: u16) -> std::result::Result<(), String> {
    let mut admin = over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string())?;
    let time = |server: &str| {
        format!(
            "api:\n  namespace: time\n  kind: Sync\n  version: v1\n  facet: configuration\nspec:\n  servers:\n    - {server}\n"
        )
    };
    match admin.apply(&time("time.cloudflare.com")) {
        Ok((true, _)) => {}
        other => return Err(format!("the apply to capture got {other:?}")),
    }
    let newest = admin
        .list(&store::Collection::of("config.Applied.v1.state"))
        .map_err(|err| err.to_string())?
        .into_iter()
        .max_by_key(|r| r.key.id.parse::<u64>().unwrap_or_default())
        .ok_or("no apply was kept")?;
    let kept = String::from_utf8_lossy(&newest.spec).into_owned();
    let field = |name: &str| value(&kept, name);
    let section = |name: &str| value(&kept, name);
    let signature: Vec<u8> = field("signature")
        .ok_or("the kept apply has no signature")
        .map(|hex| {
            (0..hex.len())
                .step_by(2)
                .filter_map(|at| u8::from_str_radix(&hex[at..at + 2], 16).ok())
                .collect()
        })?;
    let (documents, certificate) = (
        section("applied").ok_or("the kept apply has no documents")?,
        section("certificate").ok_or("the kept apply has no certificate")?,
    );
    let (parent, namespace) = (field("parent"), field("namespace"));
    match admin.apply(&time("pool.ntp.org")) {
        Ok((true, _)) => {}
        other => return Err(format!("moving the config on got {other:?}")),
    }
    let replayed = format!(
        "{:?}",
        admin.apply_kept(
            &documents,
            namespace.as_deref(),
            parent.as_deref(),
            Some((&signature, &certificate)),
        )
    );
    if replayed.starts_with("Ok((true") || !replayed.contains("made against an older config") {
        return Err(format!(
            "a replayed apply wasn't refused as made against an older config: {replayed}"
        ));
    }
    Ok(())
}

/// Applies `document`, a network.Reset.v1.action, as the admin at `port`, and
/// waits for an answer saying `phase` (and `also`), reconnecting while
/// the API drops as the link resets.
fn reset_link(
    port: u16,
    document: &str,
    phase: &str,
    also: Option<&str>,
) -> std::result::Result<(), String> {
    let admin = || over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string());
    let before: Vec<String> = admin()?
        .list(&store::Collection::of("network.Reset.v1.result"))
        .map_err(|err| err.to_string())?
        .into_iter()
        .map(|r| r.key.id)
        .collect();
    let _ = admin()?.apply(document);
    let mut last = String::new();
    wait_until("the reset's answer", Duration::from_secs(30), || {
        let Ok(mut client) = admin() else {
            return Ok(false);
        };
        let Ok(answers) = client.list(&store::Collection::of("network.Reset.v1.result")) else {
            return Ok(false);
        };
        Ok(answers
            .iter()
            .filter(|r| !before.contains(&r.key.id))
            .any(|r| {
                last = String::from_utf8_lossy(&r.spec).into_owned();
                holds(&last, phase) && also.is_none_or(|also| holds(&last, also))
            }))
    })
    .map_err(|err| format!("{err}: {last:?}"))
}

fn penetrated(port: u16) -> std::result::Result<(), String> {
    let address = format!("127.0.0.1:{port}");
    let refused = |what: &str, needs: &str, got: String| -> std::result::Result<(), String> {
        if got.starts_with("Ok(()") || got.starts_with("Ok((true") || !got.contains(needs) {
            return Err(format!("{what} wasn't refused for want of {needs}: {got}"));
        }
        Ok(())
    };
    // What a caller can't see is, to it, not there: an intent it can't run
    // answers as one the node hasn't got.
    let unseen = |what: &str, namespace: &str, kind: &str, got: String| {
        let missing = got.contains(&format!("{namespace} has no kind {kind} "))
            || got.contains(&format!("no plugin owns the namespace `{namespace}`"));
        if got.starts_with("Ok((true") || !missing {
            return Err(format!(
                "{what} wasn't answered as if {namespace}.{kind} weren't there: {got}"
            ));
        }
        Ok(())
    };
    let fuzz = "api:\n  namespace: fuzz\n  kind: Note\n  version: v1\nspec:\n  name: x\n";
    let offer = "api:\n  namespace: network\n  kind: Offer\n  version: v1\n  facet: check\nspec:\n  link: eth0\n";
    let reset = |link: &str| {
        format!(
            "api:\n  namespace: network\n  kind: Reset\n  version: v1\n  facet: action\nspec:\n  link: {link}\n"
        )
    };
    let phrase = store::Key::only("trust.Recovery.v1.secret");
    // A real release's manifest and signature, so an upgrade gets past the
    // client's own checks to the node's.
    let release =
        host::upgrade::read(&Image::Reboot.release(true)).map_err(|err| err.to_string())?;
    // Each permission alone: every call another permission guards is
    // refused, naming the permission it needs where the caller can see what
    // it asked for, and answered as if it weren't there where it can't.
    // Allowed calls aren't made, so nothing changes.
    for permission in [
        "r",
        "w",
        "x:node.Reboot",
        "x:boot.Upgrade",
        "x:inference.Generation",
        "r:trust.Recovery",
        "x:network.Offer",
        "x:inference.Purge",
        "x:network.Reset",
    ] {
        let credentials = credentials::client(
            &format!("only-{}", permission.replace(':', "-")),
            &[permission],
            "access-ca",
        )
        .map_err(|err| err.to_string())?;
        let mut client =
            store::client::Client::connect_tls(&address, &credentials, Some(AFTER_BOOT))
                .map_err(|err| err.to_string())?;
        let who = format!("a client with only {permission}");
        if permission != "r" {
            let got = format!(
                "{:?}",
                client.list(&store::Collection::of("network.Link.v1.state"))
            );
            if got != "Ok([])" {
                return Err(format!("{who}'s read saw something: {got}"));
            }
        }
        // What an intent does is read with r, or by whoever may run it.
        let about = client
            .get(&store::Key::only("network.Reset.v1.action.schema"))
            .map_err(|err| err.to_string())?;
        if about.is_some() != ["r", "x:network.Reset"].contains(&permission) {
            return Err(format!("{who} read about a link reset: {about:?}"));
        }
        let unseen = |what: &str, namespace: &str, kind: &str, got: String| match permission {
            "r" => refused(
                what,
                &format!("needs x on it, such as x:{namespace}.{kind}"),
                got,
            ),
            _ => unseen(what, namespace, kind, got),
        };
        if permission != "w" {
            refused(
                &format!("{who}'s apply"),
                "w",
                format!("{:?}", client.apply(fuzz)),
            )?;
        }
        if permission != "x:node.Reboot" {
            unseen(
                &format!("{who}'s reboot"),
                "node",
                "Reboot",
                format!("{:?}", client.reboot()),
            )?;
        }
        if permission != "x:boot.Upgrade" {
            let stamp = release
                .stamp
                .as_ref()
                .ok_or("the upgrade fixture has no stamp")?;
            let got = format!(
                "{:?}",
                client.upgrade(
                    &release.boot[..],
                    release.boot.len() as u64,
                    &release.manifest,
                    &release.signature,
                    release.certificate.as_deref(),
                    (&stamp.text, &stamp.signature),
                )
            );
            refused(&format!("{who}'s upgrade"), "x:boot.Upgrade", got)?;
        }
        if permission != "x:inference.Generation" {
            let request = store::api::inference::GenerateRequest {
                model: "stories".into(),
                prompt: "x".into(),
                tokens: 1,
                ..Default::default()
            };
            let got = format!("{:?}", client.generate(request, |_| false));
            refused(&format!("{who}'s generate"), "x:inference.Generation", got)?;
        }
        if permission != "r:trust.Recovery" {
            let fetched = format!("{:?}", client.fetch(&phrase));
            if fetched != "Ok(None)" {
                return Err(format!("{who}'s fetch got {fetched}"));
            }
            let rotation = "api:\n  namespace: trust\n  kind: Rotation\n  version: v1\n  facet: action\nspec:\n  secret: recovery\n";
            unseen(
                &format!("{who}'s phrase rotation"),
                "trust",
                "Rotation",
                format!("{:?}", client.apply(rotation)),
            )?;
        }
        if permission != "x:network.Offer" {
            unseen(
                &format!("{who}'s probe"),
                "network",
                "Offer",
                format!("{:?}", client.apply(offer)),
            )?;
        }
        if permission != "x:inference.Purge" {
            let purge = "api:\n  namespace: inference\n  kind: Purge\n  version: v1\n  facet: action\nspec:\n";
            unseen(
                &format!("{who}'s purge"),
                "inference",
                "Purge",
                format!("{:?}", client.apply(purge)),
            )?;
        }
        if permission != "x:network.Reset" {
            unseen(
                &format!("{who}'s link reset"),
                "network",
                "Reset",
                format!("{:?}", client.apply(&reset("eth0"))),
            )?;
        }
    }

    // A link reset, as the admin: eth0 goes down and comes back with its
    // carrier, the API dropping for a moment; one of a link the node
    // hasn't got fails, saying so.
    reset_link(port, &reset("eth0"), "phase=done", Some("carrier=1"))?;
    reset_link(port, &reset("nosuch"), "phase=failed", None)?;
    replayed_apply(port)?;
    // Putting the kept config back is config's alone, at boot: over the
    // API, even the admin is refused it.
    let mut admin = over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string())?;
    if let Ok(restored) = admin.restore_config(&[]) {
        return Err(format!(
            "a restore of the kept config over the API was taken: {restored:?}"
        ));
    }

    let mut admin = over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string())?;
    let settings = admin
        .config(Some("network"))
        .map_err(|err| format!("reading the config through api: {err}"))?;
    // Scoped applies: a certificate for one namespace, or one kind, applies
    // that and is refused the rest, saying what it would need.
    let scoped_with = |scopes: &[&str]| -> std::result::Result<store::client::Client, String> {
        let credentials =
            credentials::client(&format!("scoped-{}", scopes.join("+")), scopes, "access-ca")
                .map_err(|err| err.to_string())?;
        let mut client =
            store::client::Client::connect_tls(&address, &credentials, Some(AFTER_BOOT))
                .map_err(|err| err.to_string())?;
        client
            .sign_as(&credentials::signer().map_err(|err| err.to_string())?)
            .map_err(|err| err.to_string())?;
        Ok(client)
    };
    let scoped = |scope: &str| scoped_with(&[scope]);
    // The network config's Hostname reads the disk's size in an
    // expression, which the one applying must be able to read: w:network
    // alone is refused for it, saying so.
    match scoped("w:network")?.apply(&settings) {
        Ok((false, verdicts))
            if verdicts.iter().any(|v| {
                v.rejection.as_deref().is_some_and(|why| {
                    why.contains("reads storage.Disk.v1.state, which this node doesn't have")
                })
            }) => {}
        other => {
            return Err(format!(
                "w:network alone applying config that reads the disk got {other:?}"
            ));
        }
    }
    let mut network = scoped_with(&["w:network", "r:storage.Disk"])?;
    match network.apply(&settings) {
        Ok((true, _)) => {}
        other => {
            return Err(format!(
                "apply:network applying network config got {other:?}"
            ));
        }
    }
    // Applying a namespace's config reads only that config: its own, to
    // edit from, and nothing else the node holds.
    if let Err(err) = network.config(Some("network")) {
        return Err(format!(
            "apply:network couldn't read network's config: {err}"
        ));
    }
    for (what, got) in [
        (
            "time's config",
            format!("{:?}", network.config(Some("time"))),
        ),
        (
            "the network's state",
            format!(
                "{:?}",
                network.list(&store::Collection::of("network.Link.v1.state"))
            ),
        ),
        ("conditions", format!("{:?}", network.conditions(None))),
        ("logs", format!("{:?}", network.logs(None, 5))),
        (
            "the history",
            format!(
                "{:?}",
                network.list(&store::Collection::of("history.Change.v1.state"))
            ),
        ),
        (
            "expanded config",
            format!(
                "{:?}",
                network.list(&store::Collection::new(
                    "config",
                    &store::configuration::expanded_type("config"),
                ))
            ),
        ),
        (
            "the network's expanded config",
            format!(
                "{:?}",
                network.list(&store::Collection::new(
                    "network",
                    &store::configuration::expanded_type("network"),
                ))
            ),
        ),
    ] {
        refused(&format!("apply:network's read of {what}"), "", got)?;
    }
    let time = "api:\n  namespace: time\n  kind: Sync\n  version: v1\n  facet: configuration\nspec:\n  servers:\n    - time.cloudflare.com\n";
    let time_now = admin
        .config(Some("time"))
        .map_err(|err| format!("reading time's config: {err}"))?;
    // Based on another namespace, it's refused the same whether its read
    // of that namespace is right or wrong: nothing to learn from.
    let based_right = format!(
        "{:?}",
        network.apply_with_parent(time, Some("time"), &time_now)
    );
    let based_wrong = format!(
        "{:?}",
        network.apply_with_parent(time, Some("time"), &format!("{time_now}# not so\n"))
    );
    if based_right.starts_with("Ok((true") || based_right != based_wrong {
        return Err(format!(
            "apply:network's apply based on time's config: right {based_right}, wrong {based_wrong}"
        ));
    }
    // A sensitive value never leaks through the stale-edit check: an
    // honest edit from a masked read commits; and one who may not apply
    // there gets the same answer whether their guess at the value is right
    // or wrong.
    let credential = |name: &str, token: &str| {
        format!(
            "api:\n  namespace: fixture\n  kind: Credential\n  version: v1\nspec:\n  name: {name}\n  token: {token}\n"
        )
    };
    match admin.apply(&credential("test", "hunter2")) {
        Ok((true, _)) => {}
        other => return Err(format!("applying a credential got {other:?}")),
    }
    let read = admin
        .config(Some("fixture"))
        .map_err(|err| format!("reading fixture's config: {err}"))?;
    if read.contains("hunter2") {
        return Err(format!("the config read back a sensitive value: {read}"));
    }
    let edited = format!(
        "{}---\n{}",
        read.trim_end_matches('\n').to_owned() + "\n",
        credential("second", "s3cond")
    );
    match admin.apply_with_parent(&edited, Some("fixture"), &read) {
        Ok((true, _)) => {}
        other => {
            return Err(format!(
                "an honest edit from a masked read wasn't taken: {other:?}"
            ));
        }
    }
    // A field sensitive in one kind is plain in another of the same name:
    // a Remark's token reads back as written, applied back unchanged with
    // the masked Credential beside it.
    let remark = "api:\n  namespace: fixture\n  kind: Remark\n  version: v1\nspec:\n  name: note\n  token: written-plain\n";
    let with_remark = admin
        .config(Some("fixture"))
        .map_err(|err| format!("reading fixture's config: {err}"))?;
    let both = format!(
        "{}---\n{remark}",
        with_remark.trim_end_matches('\n').to_owned() + "\n"
    );
    match admin.apply_with_parent(&both, Some("fixture"), &with_remark) {
        Ok((true, _)) => {}
        other => {
            return Err(format!(
                "applying a Remark beside the Credentials got {other:?}"
            ));
        }
    }
    let back = admin
        .config(Some("fixture"))
        .map_err(|err| format!("reading fixture's config: {err}"))?;
    match admin.apply_with_parent(&back, Some("fixture"), &back) {
        Ok((true, _)) => {}
        other => {
            return Err(format!(
                "applying fixture's config back unchanged got {other:?}"
            ));
        }
    }
    let again = admin
        .config(Some("fixture"))
        .map_err(|err| format!("reading fixture's config: {err}"))?;
    if !again.contains("token: written-plain") || again.contains("hunter2") {
        return Err(format!(
            "a Remark's plain token wasn't kept as written, or a Credential's showed: {again}"
        ));
    }
    let now = admin
        .config(Some("fixture"))
        .map_err(|err| format!("reading fixture's config: {err}"))?;
    let mask = now
        .lines()
        .filter_map(|l| l.trim().strip_prefix("token: "))
        .find(|token| token.contains('\u{2022}'))
        .unwrap_or_default()
        .to_owned();
    let guess = |token: &str| now.replacen(&mask, token, 1);
    let mut answer = |guess: &str| {
        format!(
            "{:?}",
            network.apply_with_parent(&credential("test", "x"), Some("fixture"), guess)
        )
    };
    let (right, wrong) = (answer(&guess("hunter2")), answer(&guess("hunter3")));
    if right != wrong {
        return Err(format!(
            "a right guess at a sensitive value was answered unlike a wrong one: {right} / {wrong}"
        ));
    }
    // Refused, whichever check comes first: the read it would edit from
    // (time's config isn't its to read) or the apply itself.
    refused(
        "apply:network's time config",
        "time",
        format!("{:?}", network.apply(time)),
    )?;
    let inference = admin
        .config(Some("inference"))
        .map_err(|err| format!("reading the config through api: {err}"))?;
    let mut models = scoped("w:inference.Model")?;
    if inference.contains("kind: Model") {
        match models.apply(&inference) {
            Ok((true, _)) => {}
            other => {
                return Err(format!(
                    "apply:inference.Model applying Models got {other:?}"
                ));
            }
        }
    }
    // A grant on one kind cannot write a sibling of that kind. The
    // fixture owns both and publishes both on this test node.
    let mut credentials_only = scoped("w:fixture.Credential")?;
    refused(
        "w:fixture.Credential applying a Remark",
        "needs w",
        format!("{:?}", credentials_only.apply(remark)),
    )?;
    refused(
        "w:inference.Model applying a Remark",
        "needs w",
        format!("{:?}", models.apply(remark)),
    )?;
    // Scopes cli won't issue: a version in one, a scope on read, and
    // the permission that's gone.
    for wrong in [
        "w:inference.Model.v1.configuration",
        "apply:inference.Model.v1.configuration",
        "read:network",
        "models",
    ] {
        if credentials::client(&format!("wrong-{wrong}"), &[wrong], "access-ca").is_ok() {
            return Err(format!("credentials were issued for {wrong}"));
        }
    }
    // A signer from another organization's ceremony: its own config CA,
    // which this node's anchors don't name.
    let other = host::ceremony::Ceremony::new(work().join("intruder-ceremony"));
    ceremony::found(&other).map_err(|err| err.to_string())?;
    let intruder = credentials::issue(
        &other.dir,
        "signer",
        "intruder",
        &["w"],
        &other.dir.join("intruder.pki"),
    )
    .map_err(|err| err.to_string())?;
    let mut foreign = store::client::Client::connect_tls(
        &address,
        &credentials::admin().map_err(|err| err.to_string())?,
        Some(AFTER_BOOT),
    )
    .map_err(|err| err.to_string())?;
    foreign.sign_as(&intruder).map_err(|err| err.to_string())?;
    if let Ok((true, _)) = foreign.apply(&settings) {
        return Err("config signed by another organization's signer was taken".into());
    }
    // Too big to be config: refused, and the node still answers.
    let huge = format!("{settings}# {}\n", "x".repeat(8 << 20));
    if let Ok((true, _)) = admin.apply(&huge) {
        return Err("an 8 MiB apply was taken".into());
    }
    // An upgrade that says it's a terabyte and sends five bytes.
    let stamp = release
        .stamp
        .as_ref()
        .ok_or("the upgrade fixture has no stamp")?;
    let size = 1 << 40;
    match admin.upgrade(
        &b"short"[..],
        size,
        &release.manifest,
        &release.signature,
        release.certificate.as_deref(),
        (&stamp.text, &stamp.signature),
    ) {
        Ok(()) => return Err("an upgrade that lied about its size was taken".into()),
        Err(why)
            if why
                .to_string()
                .contains(&format!("an image of {size} bytes")) => {}
        Err(why) => return Err(format!("the node didn't refuse the declared size: {why}")),
    }
    let mut after = over_apid(port, Some(AFTER_BOOT)).map_err(|err| err.to_string())?;
    after
        .list(&store::Collection::of("network.Link.v1.state"))
        .map_err(|err| format!("the node stopped answering after the attempts: {err}"))?;
    // An attestation for one nonce is no good for another.
    let evidence = after
        .attest(&[1u8; 32])
        .map(attest::Evidence::from)
        .map_err(|err| format!("attesting through api: {err}"))?;
    if attest::verify(&evidence, &[2u8; 32], &after.exporter()).is_ok() {
        return Err("an attestation verified for a nonce it wasn't made for".into());
    }
    Ok(())
}
