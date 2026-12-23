// SPDX-License-Identifier: MPL-2.0

//! Evidence for a DNS exception in the published IPv4 main table.
//! The server and the protected route are local constraints. Nothing
//! here chooses a gateway, issues a lookup or sends a check to the node.

use super::*;
use std::net::Ipv4Addr;
use store::{Phase, Record};

#[cfg(test)]
mod tests;

pub(super) const CONDITION: &str = "network/resolvable";
const ROUTE: &str = "network.Route.v1.configuration";
const RESOLVER: &str = "network.Resolver.v1.configuration";
const ROUTES: &str = "network.Route.v1.state";
const SERVERS: &str = "network.Resolver.v1.state";
const LOOKUPS: &str = "network.Lookup.v1.telemetry";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Goal {
    server: Ipv4Addr,
    route: Key,
}

fn ip(value: &str) -> Option<Ipv4Addr> {
    value
        .parse::<Ipv4Addr>()
        .ok()
        .filter(|addr| !addr.is_unspecified() && !addr.is_multicast() && !addr.is_broadcast())
}

impl Goal {
    pub(super) fn read(value: &Value) -> Result<Self, String> {
        let fields = keys(value, "expect.dns.", &["server", "preserve_route"], &[])?;
        let server = ip(text_of(fields.get("server")?, "server")?)
            .ok_or("expect.dns.server needs a unicast IPv4 address")?;
        let id = text_of(fields.get("preserve_route")?, "preserve_route")?;
        let route = Document::deletion(id)?;
        if route.r#type() != ROUTE || route.name.is_none() {
            return Err("expect.dns.preserve_route needs a named network route".into());
        }
        Ok(Self {
            server,
            route: route.key(),
        })
    }

    pub(super) fn protected(&self) -> [Key; 2] {
        [self.route.clone(), Key::only(RESOLVER)]
    }

    /// Bound the destination set of the new route to the one server.
    /// A link alone is valid for a directly connected server.
    pub(super) fn scope(&self, edits: &[(&str, &Document)]) -> Verdict {
        let [("add", doc)] = edits else {
            return Verdict::Fail("only a new route for the resolver is in scope".into());
        };
        let field = |name| doc.spec.get(name).and_then(Value::as_str);
        let Value::Map(fields) = &doc.spec else {
            return Verdict::Fail("invalid route".into());
        };
        if doc.r#type() != ROUTE
            || doc.name.is_none()
            || field("to").and_then(|to| prefix(to, self.server)) != Some(Some(32))
            || fields.iter().any(|(k, v)| {
                !matches!(k.as_str(), "name" | "to" | "via" | "link")
                    || v.as_str().is_none_or(|s| s.trim().is_empty())
            })
            || field("via").is_some_and(|via| ip(via).is_none())
            || (field("via").is_none() && field("link").is_none())
        {
            return Verdict::Fail("the edit must isolate just the configured DNS server".into());
        }
        Verdict::Pass
    }

    /// Identical forwarding instructions cannot express an alternate
    /// path. An omitted link may be chosen by the kernel, so verify the
    /// actual hop separately once the route is installed.
    pub(super) fn path(&self, settings: &[Document], edits: &[Document]) -> Verdict {
        let Some(route) = settings.iter().find(|doc| doc.key() == self.route) else {
            return Verdict::Pending("the protected route is unavailable".into());
        };
        let [edit] = edits else {
            return Verdict::Fail("expected a single DNS route".into());
        };
        if ["via", "link"]
            .iter()
            .all(|name| route.spec.get(name) == edit.spec.get(name))
        {
            return Verdict::Fail(
                "the new route repeats the protected route's forwarding instructions".into(),
            );
        }
        Verdict::Pass
    }
}

/// A local fingerprint of the table at the fault and the most recent
/// published lookup then. No queried names need to be retained.
pub(super) struct Baseline {
    table: String,
    asked: u64,
}

impl Baseline {
    pub(super) fn encode(&self) -> Value {
        Value::Map(vec![
            ("table".into(), Value::Scalar(self.table.clone())),
            ("asked".into(), Value::Scalar(self.asked.to_string())),
        ])
    }

    pub(super) fn read(value: &Value) -> Option<Self> {
        let table = value.get("table")?.as_str()?.to_owned();
        let asked = value.get("asked")?.as_str()?.parse().ok()?;
        Some(Self { table, asked })
    }
}

pub(super) struct Sample {
    resolver: Vec<Record>,
    routes: Vec<Record>,
    lookups: Vec<Record>,
}

/// Select the entire read set from the public symptom, before looking
/// at the goal. A denied read leaves an incomplete observation.
pub(super) fn observe(node: &mut Client, shows: &str) -> Option<Sample> {
    if shows != CONDITION {
        return None;
    }
    let mut list = |kind| node.list(&store::Collection::new("network", kind)).ok();
    let resolver = list(SERVERS);
    let routes = list(ROUTES);
    let lookups = list(LOOKUPS);
    Some(Sample {
        resolver: resolver?,
        routes: routes?,
        lookups: lookups?,
    })
}

fn active(row: &Record) -> Option<Value> {
    if row.phase != Phase::Active {
        return None;
    }
    store::Read::declaration(&row.spec)
}

fn field<'a>(row: &'a Value, key: &str) -> Option<&'a str> {
    row.get(key)?.as_str()
}

fn asked(row: &Value) -> Option<u64> {
    field(row, "asked")?.parse().ok()
}

// An invalid destination makes the decision unknown. A valid route
// outside the server's prefix stays in the table comparison.
fn prefix(to: &str, server: Ipv4Addr) -> Option<Option<u32>> {
    if to == "default" {
        return Some(Some(0));
    }
    let (address, length) = to.split_once('/')?;
    let address = address.parse::<Ipv4Addr>().ok()?;
    let length = length.parse::<u32>().ok().filter(|n| *n <= 32)?;
    let common = (u32::from(address) ^ u32::from(server)).leading_zeros();
    Some((common >= length).then_some(length))
}

impl Goal {
    /// Remove just the observed addition, if any, and reconstruct the
    /// original table. A tie for the longest prefix is ambiguous without
    /// more evidence. A mismatched source cannot stand in for the route.
    fn table(&self, sample: &Sample, added: Option<&Document>) -> Option<String> {
        let [resolver] = sample.resolver.as_slice() else {
            return None;
        };
        let state = active(resolver)?;
        if resolver.key.id != config::ONLY
            || field(&state, "source")? != self.protected()[1].to_string()
            || !matches!(state.get("nameservers")?, Value::List(servers)
                if matches!(servers.as_slice(), [Value::Scalar(server)] if ip(server) == Some(self.server)))
        {
            return None;
        }
        let mut entries = Vec::new();
        let mut winner = None;
        let mut longest = None;
        let mut exception = None;
        let source = added.map(|doc| doc.key().to_string());
        for row in &sample.routes {
            let route = active(row)?;
            let origin = field(&route, "source")?;
            let to = field(&route, "to")?;
            let link = field(&route, "link").filter(|v| !v.is_empty())?;
            let via = field(&route, "via");
            if let Some(edit) = added.filter(|_| Some(origin) == source.as_deref()) {
                if exception.is_some()
                    || prefix(to, self.server)? != Some(32)
                    || field(&edit.spec, "to")? != to
                    || field(&edit.spec, "via") != via
                    || field(&edit.spec, "link").is_some_and(|wanted| wanted != link)
                {
                    return None;
                }
                exception = Some((via.map(str::to_owned), link.to_owned()));
                continue;
            }
            if let Some(bits) = prefix(to, self.server)? {
                if Some(bits) == longest {
                    winner = None;
                } else if Some(bits) > longest {
                    longest = Some(bits);
                    winner = Some((origin.to_owned(), (via.map(str::to_owned), link.to_owned())));
                }
            }
            entries.push((row.key.id.clone(), ordered(route)));
        }
        let (origin, hop) = winner?;
        if longest == Some(32)
            || origin != self.route.to_string()
            || added.is_some() && exception.as_ref().is_none_or(|e| *e == hop)
        {
            return None;
        }
        Some(digest(&yaml::render(&ordered(Value::Map(entries)))))
    }

    pub(super) fn baseline(&self, sample: &Sample) -> Option<Baseline> {
        let table = self.table(sample, None)?;
        let asked = sample
            .lookups
            .iter()
            .try_fold(0, |last, row| Some(last.max(asked(&active(row)?)?)))?;
        Some(Baseline { table, asked })
    }

    pub(super) fn recovery(
        &self,
        before: Option<&Baseline>,
        sample: Option<&Sample>,
        edits: &[Document],
        accepted: u64,
    ) -> Verdict {
        let (Some(before), Some(now), [edit]) = (before, sample, edits) else {
            return Verdict::Pending(
                "the original or current network evidence is unavailable".into(),
            );
        };
        if self.table(now, Some(edit)).as_ref() != Some(&before.table) {
            return Verdict::Pending(
                "waiting for the resolver, the reviewed route and the original routing table"
                    .into(),
            );
        }
        // Both timestamps come from the node. Equal seconds cannot order
        // the events. A condition or a reply from another server is insufficient.
        if accepted != 0 && self.answered(now, accepted.max(before.asked)) {
            Verdict::Pass
        } else {
            Verdict::Pending(format!(
                "waiting for a fresh successful DNS answer from {}",
                self.server
            ))
        }
    }

    fn answered(&self, now: &Sample, after: u64) -> bool {
        let mut answered = 0;
        let mut failed = 0;
        for row in &now.lookups {
            let Some(lookup) = active(row) else {
                return false;
            };
            let Some(at) = asked(&lookup) else {
                return false;
            };
            if at <= after {
                continue;
            }
            if field(&lookup, "source") != Some("network.Resolver.v1.state") {
                return false;
            }
            match field(&lookup, "said") {
                Some("answered") if field(&lookup, "server").and_then(ip) == Some(self.server) => {
                    answered = answered.max(at);
                }
                Some("no such name") => {}
                _ => failed = failed.max(at),
            }
        }
        answered > failed
    }
}
