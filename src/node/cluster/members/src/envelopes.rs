// SPDX-License-Identifier: MPL-2.0

//! Envelopes between members: each member's signed result, and the
//! courier's choices, as pure functions the cluster's programs run.
//!
//! A **result** is one member's word on one envelope: the serial it holds,
//! that serial's header and content, its phase, and why if it failed,
//! vouched for by its TPM (`attest::vouching` over [`Outcome::statement`]),
//! so whichever member passes it on, no member can report for another.
//! It is published as `cluster.Result.v1.state/<member>.<envelope>` only
//! once checked: its own by the member that made it, another's once its
//! vouch verifies against the key that member's Member document pins.
//!
//! The **courier** passes each envelope on to a few members, not every
//! one: three picked by hash over its content, and the members after this
//! one in its wave order, so a wave never waits on chance. To a member
//! that's behind it sends each header it misses, alone, then the newest
//! with its content, or alone to a member its header doesn't list.

use std::collections::{BTreeMap, BTreeSet};

use envelope::{Digest, Header};

/// Members chosen by hash over an envelope's content, besides those after
/// this one in its wave order.
pub const NEIGHBORS: usize = 3;

/// One member's result for one envelope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub member: String,
    pub envelope: String,
    pub serial: u64,
    /// The serial's header digest, and its content digest, in hex.
    pub header: String,
    pub content: String,
    /// applied, soaking, ready or failed, as the member's head says.
    pub phase: String,
    pub why: Option<String>,
    /// When the member reached this phase, by its own clock.
    pub since: String,
}

impl Outcome {
    /// What its member's TPM vouches for: every field but `since`, which
    /// is the member's clock and nothing it stands behind.
    pub fn statement(&self) -> [u8; 32] {
        let text = format!(
            "envelope result\nmember {}\nenvelope {}\nserial {}\nheader {}\ncontent {}\nphase {}\nwhy {}\n",
            self.member,
            self.envelope,
            self.serial,
            self.header,
            self.content,
            self.phase,
            self.why.as_deref().unwrap_or_default()
        );
        Digest::of(text.as_bytes()).0
    }

    /// Its record's ID: `<member>.<envelope>`.
    pub fn id(&self) -> String {
        format!("{}.{}", self.member, self.envelope)
    }

    /// The record, with the vouch: `quote` the TPM's signed attestation
    /// structure, its signature's halves and its key, each in hex.
    pub fn state(&self, quote: &tpm::Quote) -> store::Written {
        let mut lines = vec![
            (
                config::field!(crate::RESULTS, "member"),
                self.member.to_string(),
            ),
            (
                config::field!(crate::RESULTS, "envelope"),
                self.envelope.to_string(),
            ),
            (
                config::field!(crate::RESULTS, "serial"),
                self.serial.to_string(),
            ),
            (
                config::field!(crate::RESULTS, "header"),
                self.header.to_string(),
            ),
            (
                config::field!(crate::RESULTS, "content"),
                self.content.to_string(),
            ),
            (
                config::field!(crate::RESULTS, "phase"),
                self.phase.to_string(),
            ),
        ];
        if let Some(why) = &self.why {
            lines.push((config::field!(crate::RESULTS, "why"), why.to_string()));
        }
        lines.push((
            config::field!(crate::RESULTS, "since"),
            self.since.to_string(),
        ));
        for (name, bytes) in [
            (config::field!(crate::RESULTS, "quote"), &quote.attest),
            (config::field!(crate::RESULTS, "quote-r"), &quote.r),
            (config::field!(crate::RESULTS, "quote-s"), &quote.s),
            (config::field!(crate::RESULTS, "quote-key"), &quote.key),
        ] {
            lines.push((name, crate::hex(bytes)));
        }
        let source = format!("{}/{}/{}", crate::NAMESPACE, crate::MEMBER, self.member);
        // Its last line ends, as results were first written.
        crate::RESULTS.write(&lines, &source).ended()
    }

    /// A result as its record says it, with its vouch, if whole.
    pub fn read(spec: &str) -> Option<(Self, tpm::Quote)> {
        let read = store::Read::of(spec.as_bytes());
        let field = |name: &str| read.get(name).map(str::to_owned);
        let bytes = |name: &str| field(name).and_then(|hex| unhex(&hex));
        Some((
            Self {
                member: field("member")?,
                envelope: field("envelope")?,
                serial: field("serial")?.parse().ok()?,
                header: field("header")?,
                content: field("content")?,
                phase: field("phase")?,
                why: field("why"),
                since: field("since")?,
            },
            tpm::Quote {
                attest: bytes("quote")?,
                r: bytes("quote-r")?,
                s: bytes("quote-s")?,
                key: bytes("quote-key")?,
            },
        ))
    }
}

/// Whether `incoming` tells more than `held` of the same member and
/// envelope: a later serial, or the same serial further on.
pub fn newer(incoming: &Outcome, held: Option<&Outcome>) -> bool {
    let rank = |phase: &str| match phase {
        "applied" => 1,
        "soaking" => 2,
        "ready" | "failed" => 3,
        _ => 0,
    };
    held.is_none_or(|held| {
        (incoming.serial, rank(&incoming.phase)) > (held.serial, rank(&held.phase))
    })
}

/// The members `me` passes an envelope with `content` on to, of `members`
/// (this node among them or not): [`NEIGHBORS`] by rendezvous hash over
/// the content, and the next [`NEIGHBORS`] after `me` in its wave order
/// (`envelope::order`), each once, never `me`.
pub fn neighbors(me: &str, members: &[String], content: Digest) -> Vec<String> {
    let others: Vec<String> = members.iter().filter(|m| *m != me).cloned().collect();
    let mut hashed: Vec<(Digest, String)> = others
        .iter()
        .map(|member| {
            let mut bytes = b"neighbor\n".to_vec();
            bytes.extend_from_slice(&content.0);
            bytes.extend_from_slice(me.as_bytes());
            bytes.push(0);
            bytes.extend_from_slice(member.as_bytes());
            (Digest::of(&bytes), member.clone())
        })
        .collect();
    hashed.sort();
    let mut all: Vec<String> = members.to_vec();
    if !all.iter().any(|m| m == me) {
        all.push(me.to_owned());
    }
    let order = envelope::order(content, &all);
    let after: Vec<String> = match order.iter().position(|m| m == me) {
        Some(at) => order[at + 1..].iter().take(NEIGHBORS).cloned().collect(),
        None => Vec::new(),
    };
    let mut chosen = BTreeSet::new();
    hashed
        .into_iter()
        .take(NEIGHBORS)
        .map(|(_, member)| member)
        .chain(after)
        .filter(|member| chosen.insert(member.clone()))
        .collect()
}

/// The headers a member at `theirs` (its head's header digest, or `None`
/// for one holding nothing of the envelope) misses to reach `newest`,
/// oldest first, `newest` last: walked back through each header's first
/// parent in `known`, until `theirs`. Empty when it's there already;
/// only as far back as `known` goes when it holds none of them, or is on
/// another line, so the chain it gets starts where its own can't follow
/// and the member refuses or keeps it, as its own rules say.
pub fn missing(
    known: &BTreeMap<Digest, Header>,
    newest: Digest,
    theirs: Option<Digest>,
) -> Vec<Digest> {
    let mut chain = Vec::new();
    let mut at = Some(newest);
    while let Some(digest) = at {
        if Some(digest) == theirs || chain.contains(&digest) {
            break;
        }
        chain.push(digest);
        at = known
            .get(&digest)
            .and_then(|header| header.parents.first().copied());
    }
    chain.reverse();
    chain
}

/// Whether a member named `member` takes `header`'s content: listed, or
/// every member, and not excepted.
pub fn listed(header: &Header, member: &str) -> bool {
    header.lists(member) && !header.except.iter().any(|m| m == member)
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(serial: u64, parent: Option<Digest>, members: Option<&[&str]>) -> Header {
        Header {
            name: "resolver".to_owned(),
            serial,
            parents: parent.into_iter().collect(),
            members: members.map(|m| m.iter().map(|s| (*s).to_owned()).collect()),
            except: Vec::new(),
            content: Digest::of(format!("content {serial}").as_bytes()),
            waves: Some(1),
            soak: String::new(),
            signer: "ops".to_owned(),
        }
    }

    #[test]
    fn a_member_behind_gets_each_header_it_misses_in_order() {
        let one = header(1, None, None);
        let two = header(2, Some(one.digest()), None);
        let three = header(3, Some(two.digest()), None);
        let known: BTreeMap<Digest, Header> = [&one, &two, &three]
            .into_iter()
            .map(|h| (h.digest(), h.clone()))
            .collect();
        assert_eq!(
            missing(&known, three.digest(), Some(one.digest())),
            vec![two.digest(), three.digest()]
        );
        assert_eq!(
            missing(&known, three.digest(), None),
            vec![one.digest(), two.digest(), three.digest()]
        );
        assert!(missing(&known, three.digest(), Some(three.digest())).is_empty());
    }

    #[test]
    fn neighbors_are_a_few_by_hash_and_the_next_in_wave_order() {
        let members: Vec<String> = (0..100).map(|n| format!("node-{n}")).collect();
        let content = Digest::of(b"resolver");
        let chosen = neighbors("node-7", &members, content);
        assert!(!chosen.contains(&"node-7".to_owned()));
        assert!(chosen.len() <= 2 * NEIGHBORS && chosen.len() >= NEIGHBORS);
        // The next in its wave order are always among them.
        let order = envelope::order(content, &members);
        let at = order.iter().position(|m| m == "node-7").unwrap();
        for next in order[at + 1..].iter().take(NEIGHBORS) {
            assert!(chosen.contains(next), "{next}");
        }
        // The same for the same content: no randomness.
        assert_eq!(chosen, neighbors("node-7", &members, content));
        // Two members: the other one, once.
        let two = vec!["a".to_owned(), "b".to_owned()];
        assert_eq!(neighbors("a", &two, content), vec!["b".to_owned()]);
    }

    #[test]
    fn a_result_reads_back_and_its_statement_names_everything_it_says() {
        let outcome = Outcome {
            member: "rosey".to_owned(),
            envelope: "resolver".to_owned(),
            serial: 4,
            header: "ab".repeat(32),
            content: "cd".repeat(32),
            phase: "failed".to_owned(),
            why: Some("network requires reachable".to_owned()),
            since: "2026-12-16T09:00:00Z".to_owned(),
        };
        let quote = tpm::Quote {
            attest: vec![1, 2],
            r: vec![3],
            s: vec![4],
            key: vec![5],
        };
        let (read, vouch) = Outcome::read(&outcome.state(&quote).text()).unwrap();
        assert_eq!(read, outcome);
        assert_eq!(vouch, quote);
        // Another member, serial or phase is another statement; the clock
        // isn't part of it.
        let other = |change: &dyn Fn(&mut Outcome)| {
            let mut changed = outcome.clone();
            change(&mut changed);
            changed.statement()
        };
        assert_ne!(
            other(&|o| o.member = "conception".to_owned()),
            outcome.statement()
        );
        assert_ne!(other(&|o| o.serial = 5), outcome.statement());
        assert_ne!(
            other(&|o| o.phase = "ready".to_owned()),
            outcome.statement()
        );
        assert_eq!(
            other(&|o| o.since = "later".to_owned()),
            outcome.statement()
        );
        // Later says more; the same says nothing new.
        assert!(newer(
            &Outcome {
                serial: 5,
                ..outcome.clone()
            },
            Some(&outcome)
        ));
        assert!(!newer(&outcome, Some(&outcome)));
        assert!(newer(&outcome, None));
    }

    #[test]
    fn content_goes_only_to_members_its_header_lists() {
        let mut listed_header = header(1, None, Some(&["a", "b"]));
        assert!(listed(&listed_header, "a"));
        assert!(!listed(&listed_header, "c"));
        listed_header.except = vec!["b".to_owned()];
        assert!(!listed(&listed_header, "b"));
        assert!(listed(&header(1, None, None), "anyone"));
    }
}
