// SPDX-License-Identifier: MPL-2.0

//! Whether the node can resolve names. Each name server the resolver
//! names is asked a question (`network::dns`) every 30 s, and at once when
//! the servers change; and every lookup a program on the node makes passes
//! through the node's own resolver (`forward`), which says here what the
//! servers said. `network/resolvable` holds while a server answers and no
//! name a program looked up in the last hour went unanswered: a name
//! server that answers its own question but drops the names the node
//! needs, as one cut off from the internet does, isn't resolving. A name
//! that went unanswered is asked again on the same 30 s, so the condition
//! clears as soon as the servers answer it, whether or not the program
//! that wanted it asks again.

use std::{
    collections::BTreeMap,
    net::{Ipv4Addr, UdpSocket},
    sync::{Condvar, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::dns;
use controller::Trigger;

/// How often the servers are asked.
const EVERY: Duration = Duration::from_secs(30);
/// How long a server has to answer, and how many times it's asked.
const WAIT: Duration = Duration::from_secs(2);
const TRIES: usize = 2;

/// How long after a program last looked a name up it still counts.
const KEPT: Duration = Duration::from_secs(3600);
/// The most names kept: past it, the one looked up longest ago goes.
const MOST: usize = 64;

/// The servers the node's resolver passes questions to, for the live
/// checks, which ask them directly.
static SERVERS: Mutex<Vec<Ipv4Addr>> = Mutex::new(Vec::new());

/// The name servers the node uses.
pub fn servers() -> Vec<Ipv4Addr> {
    SERVERS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// What the name servers said of a name, the last time it was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Answered(Ipv4Addr),
    NoSuchName(Ipv4Addr),
    Failed(&'static str),
    NoAnswer,
}

impl Said {
    /// Whether a name server settled the question.
    fn settled(&self) -> bool {
        matches!(self, Said::Answered(_) | Said::NoSuchName(_))
    }

    /// What a reply from `server` says, by its response code.
    pub fn of(reply: &[u8], server: Ipv4Addr) -> Option<Said> {
        let [_, _, flags, codes, ..] = *reply else {
            return None;
        };
        if flags & 0x80 == 0 {
            return None;
        }
        Some(match codes & 0x0f {
            0 => Said::Answered(server),
            3 => Said::NoSuchName(server),
            2 => Said::Failed("a server failure"),
            5 => Said::Failed("refused"),
            1 => Said::Failed("a format error"),
            _ => Said::Failed("an error"),
        })
    }
}

/// A name a program looked up.
#[derive(Clone, Debug)]
struct Lookup {
    said: Said,
    /// When it began saying that.
    since: SystemTime,
    /// When a program last looked it up.
    asked: Instant,
    asked_at: SystemTime,
}

/// The servers to ask, and what each did when last asked.
#[derive(Default)]
pub struct Resolving {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    servers: Vec<Ipv4Addr>,
    answered: BTreeMap<Ipv4Addr, bool>,
    lookups: BTreeMap<String, Lookup>,
}

impl Resolving {
    /// Asks `servers` from now on, at once if they changed.
    pub fn set(&self, servers: &[Ipv4Addr]) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.servers != servers {
            state.servers = servers.to_vec();
            *SERVERS.lock().unwrap_or_else(|e| e.into_inner()) = servers.to_vec();
            self.changed.notify_all();
        }
    }

    /// What the servers said when a program looked `name` up; true when
    /// that changes what the node publishes.
    pub fn heard(&self, name: &str, said: Said) -> bool {
        let name = name.trim_end_matches('.').to_ascii_lowercase();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let now = (Instant::now(), SystemTime::now());
        let changed = match state.lookups.get_mut(&name) {
            Some(lookup) => {
                let changed = lookup.said != said;
                if changed {
                    lookup.said = said;
                    lookup.since = now.1;
                }
                // Published at most once a minute for a lookup alone.
                let stale = now.0.duration_since(lookup.asked) >= Duration::from_secs(60);
                if changed || stale {
                    lookup.asked = now.0;
                    lookup.asked_at = now.1;
                }
                changed || stale
            }
            None => {
                state.lookups.insert(
                    name,
                    Lookup {
                        said,
                        since: now.1,
                        asked: now.0,
                        asked_at: now.1,
                    },
                );
                true
            }
        };
        forget(&mut state.lookups);
        changed
    }

    /// Each name looked up, as `network.Lookup.v1.telemetry` says it.
    pub fn lookups(&self) -> Vec<(String, store::Written)> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        forget(&mut state.lookups);
        let seconds = |at: SystemTime| at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        state
            .lookups
            .iter()
            .map(|(name, lookup)| {
                let mut lines = match &lookup.said {
                    Said::Answered(server) => vec![
                        (
                            config::field!(crate::observed::LOOKUP_STATE, "said"),
                            "answered".to_owned(),
                        ),
                        (
                            config::field!(crate::observed::LOOKUP_STATE, "server"),
                            server.to_string(),
                        ),
                    ],
                    Said::NoSuchName(server) => vec![
                        (
                            config::field!(crate::observed::LOOKUP_STATE, "said"),
                            "no such name".to_owned(),
                        ),
                        (
                            config::field!(crate::observed::LOOKUP_STATE, "server"),
                            server.to_string(),
                        ),
                    ],
                    Said::Failed(why) => vec![
                        (
                            config::field!(crate::observed::LOOKUP_STATE, "said"),
                            "failed".to_owned(),
                        ),
                        (
                            config::field!(crate::observed::LOOKUP_STATE, "why"),
                            (*why).to_owned(),
                        ),
                    ],
                    Said::NoAnswer => vec![(
                        config::field!(crate::observed::LOOKUP_STATE, "said"),
                        "no answer".to_owned(),
                    )],
                };
                lines.push((
                    config::field!(crate::observed::LOOKUP_STATE, "since"),
                    seconds(lookup.since).to_string(),
                ));
                lines.push((
                    config::field!(crate::observed::LOOKUP_STATE, "asked"),
                    seconds(lookup.asked_at).to_string(),
                ));
                let spec = crate::observed::LOOKUP_STATE
                    .write(&lines, "network/network.Resolver.v1.state/default");
                (name.clone(), spec)
            })
            .collect()
    }

    /// Whether the node can resolve: true, or false and why.
    pub fn verdict(&self) -> (bool, String) {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.servers.is_empty() {
            return (false, "there are no name servers".to_owned());
        }
        let asked: Vec<_> = state
            .servers
            .iter()
            .map(|server| (server, state.answered.get(server).copied()))
            .collect();
        if asked.iter().any(|(_, answered)| *answered == Some(true)) {
            let unanswered: Vec<&str> = state
                .lookups
                .iter()
                .filter(|(_, lookup)| !lookup.said.settled())
                .map(|(name, _)| name.as_str())
                .collect();
            if unanswered.is_empty() {
                return (true, String::new());
            }
            let answering: Vec<String> = asked
                .iter()
                .filter(|(_, answered)| *answered == Some(true))
                .map(|(server, _)| server.to_string())
                .collect();
            return (
                false,
                format!(
                    "{} {} its own question, but nothing answered for {}",
                    answering.join(", "),
                    if answering.len() == 1 {
                        "answers"
                    } else {
                        "answer"
                    },
                    unanswered.join(", ")
                ),
            );
        }
        if asked.iter().any(|(_, answered)| answered.is_none()) {
            return (false, "asking the name servers".to_owned());
        }
        let silent: Vec<String> = asked.iter().map(|(server, _)| server.to_string()).collect();
        let unanswered: Vec<&str> = state
            .lookups
            .iter()
            .filter(|(_, lookup)| !lookup.said.settled())
            .map(|(name, _)| name.as_str())
            .collect();
        // Each silent server, and the names programs looked up that went
        // unanswered; with none, only the node's own question went unanswered.
        let one = silent.len() == 1;
        let why = if unanswered.is_empty() {
            format!(
                "{} {}",
                silent.join(", "),
                if one {
                    "doesn't answer"
                } else {
                    "don't answer"
                }
            )
        } else {
            format!(
                "{} {} answers for {}",
                silent.join(", "),
                if one { "doesn't have" } else { "don't have" },
                unanswered.join(", ")
            )
        };
        (false, why)
    }

    /// Asks the servers forever, pulling `trigger` whenever what they did
    /// changes, so the condition follows.
    pub fn run(&self, trigger: &Trigger) {
        let mut id: u16 = 1;
        loop {
            let (servers, unanswered) = {
                let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let unanswered: Vec<String> = state
                    .lookups
                    .iter()
                    .filter(|(_, lookup)| !lookup.said.settled())
                    .map(|(name, _)| name.clone())
                    .collect();
                (state.servers.clone(), unanswered)
            };
            let answered: BTreeMap<_, _> = servers
                .iter()
                .map(|server| {
                    id = id.wrapping_add(1);
                    (*server, ask(*server, id))
                })
                .collect();
            // The names that went unanswered, again, from the servers that
            // answer: the first to settle one says so.
            let mut settled = Vec::new();
            for name in &unanswered {
                for server in servers.iter().filter(|server| answered[*server]) {
                    id = id.wrapping_add(1);
                    if let Some(said) = ask_for(*server, name, id).filter(Said::settled) {
                        settled.push((name.clone(), said));
                        break;
                    }
                }
            }
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut changed = state.answered != answered;
            for (name, said) in settled {
                if let Some(lookup) = state.lookups.get_mut(&name) {
                    lookup.said = said;
                    lookup.since = SystemTime::now();
                    changed = true;
                }
            }
            if changed {
                state.answered = answered;
                if !trigger.pull() {
                    return;
                }
            }
            // Until it's time again, or the servers change.
            let (_state, _) = self
                .changed
                .wait_timeout_while(state, EVERY, |now| now.servers == servers)
                .unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// Forgets the names no program looked up in `KEPT`, and the longest ago
/// past `MOST`.
fn forget(lookups: &mut BTreeMap<String, Lookup>) {
    lookups.retain(|_, lookup| lookup.asked.elapsed() < KEPT);
    while lookups.len() > MOST {
        let Some(oldest) = lookups
            .iter()
            .min_by_key(|(_, lookup)| lookup.asked)
            .map(|(name, _)| name.clone())
        else {
            break;
        };
        lookups.remove(&oldest);
    }
}

/// What `server` says of `name`, asked for its IPv4 address, if it
/// answered.
fn ask_for(server: Ipv4Addr, name: &str, id: u16) -> Option<Said> {
    let query = dns::query_for(name, id).ok()?;
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.set_read_timeout(Some(WAIT)).ok()?;
    socket.connect((server, 53)).ok()?;
    let mut reply = [0; 512];
    (0..TRIES).find_map(|_| {
        socket.send(&query).ok()?;
        let len = socket.recv(&mut reply).ok()?;
        let reply = &reply[..len];
        (reply.get(..2)? == id.to_be_bytes()).then(|| Said::of(reply, server))?
    })
}

/// Whether `server` answers query `id`.
fn ask(server: Ipv4Addr, id: u16) -> bool {
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
        return false;
    };
    if socket.set_read_timeout(Some(WAIT)).is_err() || socket.connect((server, 53)).is_err() {
        return false;
    }
    let query = dns::query(id);
    let mut reply = [0; 512];
    (0..TRIES).any(|_| {
        socket.send(&query).is_ok()
            && socket
                .recv(&mut reply)
                .is_ok_and(|len| dns::answers(&reply[..len], id))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answering(servers: &[Ipv4Addr]) -> Resolving {
        let resolving = Resolving::default();
        resolving.set(servers);
        let mut state = resolving.state.lock().unwrap();
        state.answered = servers.iter().map(|server| (*server, true)).collect();
        drop(state);
        resolving
    }

    #[test]
    fn a_silent_name_server_is_named_with_what_went_unanswered() {
        let one = Ipv4Addr::new(192, 168, 0, 254);
        let other = Ipv4Addr::new(10, 0, 0, 1);
        let resolving = Resolving::default();
        resolving.set(&[one]);
        resolving.state.lock().unwrap().answered = [(one, false)].into_iter().collect();
        assert_eq!(
            resolving.verdict(),
            (false, "192.168.0.254 doesn't answer".to_owned())
        );

        // Several, and a name a program looked up that nothing answered.
        resolving.set(&[one, other]);
        resolving.state.lock().unwrap().answered =
            [(one, false), (other, false)].into_iter().collect();
        assert!(resolving.heard("time.cloudflare.com", Said::NoAnswer));
        assert_eq!(
            resolving.verdict(),
            (
                false,
                "192.168.0.254, 10.0.0.1 don't have answers for time.cloudflare.com".to_owned()
            )
        );
    }

    #[test]
    fn a_name_left_unanswered_means_names_dont_resolve() {
        let server = Ipv4Addr::new(192, 168, 1, 67);
        let resolving = answering(&[server]);
        assert_eq!(resolving.verdict(), (true, String::new()));

        // Answered, or said not to exist: the server settled it.
        assert!(resolving.heard("example.com", Said::Answered(server)));
        assert!(resolving.heard("nothing.test.", Said::NoSuchName(server)));
        assert!(resolving.verdict().0);

        // Dropped: the server answers its own question, but not this.
        assert!(resolving.heard("Time.Cloudflare.com", Said::NoAnswer));
        let (resolvable, why) = resolving.verdict();
        assert!(!resolvable);
        assert_eq!(
            why,
            "192.168.1.67 answers its own question, but nothing answered for time.cloudflare.com"
        );
        let lookups = resolving.lookups();
        let (_, spec) = lookups
            .iter()
            .find(|(name, _)| name == "time.cloudflare.com")
            .unwrap();
        let spec = spec.text();
        assert!(spec.starts_with("said: no answer\n"), "{spec}");

        // Answered again: it resolves.
        assert!(resolving.heard("time.cloudflare.com", Said::Answered(server)));
        assert!(resolving.verdict().0);
        // The same again changes nothing published.
        assert!(!resolving.heard("time.cloudflare.com", Said::Answered(server)));
    }

    #[test]
    fn a_reply_says_what_its_code_means() {
        let server = Ipv4Addr::new(10, 0, 2, 3);
        assert_eq!(
            Said::of(&[0, 1, 0x81, 0x80], server),
            Some(Said::Answered(server))
        );
        assert_eq!(
            Said::of(&[0, 1, 0x81, 0x83], server),
            Some(Said::NoSuchName(server))
        );
        assert_eq!(
            Said::of(&[0, 1, 0x81, 0x82], server),
            Some(Said::Failed("a server failure"))
        );
        // A query isn't a reply.
        assert_eq!(Said::of(&[0, 1, 0x01, 0x00], server), None);
    }
}
