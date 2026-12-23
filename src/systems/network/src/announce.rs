// SPDX-License-Identifier: MPL-2.0

//! What the node says about itself over multicast DNS (`mdns`): its
//! hostname, as `<hostname>.local`, when the Hostname document asks to
//! announce it, and each service a Service document names, as DNS-SD
//! lists services; and what it hears of other hosts' services of those
//! types. Which answer a query gets, sent where and out of which link, is
//! worked out here, with no sockets, so it's tested on the host; the
//! responder in `main.rs` sends and receives.
//!
//! A node on several links answers each query with its address on the
//! querier's subnet, out of that link: another subnet's address would be
//! no use to the querier.

use std::net::{Ipv4Addr, SocketAddrV4};

use mdns::{Found, GROUP, Message, PORT, Question, Record, Service, Type};

use crate::settings::ServiceSettings;

/// The longest a reply to a one-shot query may be kept, as RFC 6762 asks:
/// such a querier isn't a full mDNS host and won't hear the name change.
const ONE_SHOT_TTL: u32 = 10;

/// What the node announces: its hostname, each of its addresses with its
/// prefix length, and its services.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Own {
    pub hostname: Option<String>,
    pub addresses: Vec<(Ipv4Addr, u8)>,
    pub services: Vec<ServiceSettings>,
}

impl Own {
    /// The node's name under `.local`, if it announces one.
    pub fn name(&self) -> Option<String> {
        Some(format!("{}.{}", self.hostname.as_ref()?, mdns::DOMAIN))
    }

    /// Every record the node answers with on the link where its address is
    /// `via`: its name's, then each service's, which names it as its host.
    pub fn records(&self, via: Ipv4Addr) -> Option<Vec<Record>> {
        let name = self.name()?;
        let mut records = mdns::host(&name, &[via]);
        for service in &self.services {
            records.extend(
                Service {
                    instance: service.name.clone(),
                    r#type: service.r#type.clone(),
                    host: name.clone(),
                    port: service.port,
                    text: service.text.clone(),
                }
                // The host's address is already there.
                .records(&[]),
            );
        }
        Some(records)
    }

    /// The service types the node announces, each asked about to hear the
    /// others of its type.
    pub fn types(&self) -> Vec<String> {
        let mut types: Vec<String> = self.services.iter().map(|s| s.r#type.clone()).collect();
        types.sort();
        types.dedup();
        types
    }

    /// The address on the same subnet as `peer`, if the node has one.
    pub fn facing(&self, peer: Ipv4Addr) -> Option<Ipv4Addr> {
        self.addresses
            .iter()
            .find(|(address, prefix)| same_subnet(*address, peer, *prefix))
            .map(|(address, _)| *address)
    }
}

fn same_subnet(a: Ipv4Addr, b: Ipv4Addr, prefix: u8) -> bool {
    let mask = u32::MAX
        .checked_shl(32 - u32::from(prefix.min(32)))
        .unwrap_or(0);
    u32::from(a) & mask == u32::from(b) & mask
}

/// A message to send: its bytes, where to, and the node's address on the
/// link it goes out of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Send {
    pub bytes: Vec<u8>,
    pub to: SocketAddrV4,
    pub via: Ipv4Addr,
}

/// The reply to `bytes`, received from `from`, if it asks for a name the
/// node holds: to the group, or straight back when the querier asked for
/// that or sent from another port than mDNS's, a one-shot query, which
/// then gets its own ID and questions back.
pub fn reply(bytes: &[u8], from: SocketAddrV4, own: &Own) -> Option<Send> {
    let query = Message::parse(bytes).ok()?;
    if query.response {
        return None;
    }
    let via = own.facing(*from.ip())?;
    let records = own.records(via)?;
    let asked: Vec<&Question> = query
        .questions
        .iter()
        .filter(|question| !mdns::answers(question, &records).is_empty())
        .collect();
    // A name of the node's asked for a type it hasn't got, such as an IPv6
    // address: said at once, with an NSEC of the types it has (RFC 6762
    // §6.1), so the querier doesn't wait for an answer that won't come.
    let negative: Vec<(&Question, Record)> = query
        .questions
        .iter()
        .filter(|question| mdns::answers(question, &records).is_empty())
        .filter_map(|question| {
            let theirs: Vec<&Record> = records
                .iter()
                .filter(|record| mdns::same(&record.name, &question.name))
                .collect();
            let ttl = theirs.first()?.ttl;
            Some((question, mdns::nsec(&question.name, ttl, &theirs).ok()?))
        })
        .collect();
    if asked.is_empty() && negative.is_empty() {
        return None;
    }
    let one_shot = from.port() != PORT;
    let direct = one_shot
        || asked
            .iter()
            .copied()
            .chain(negative.iter().map(|(question, _)| *question))
            .all(|question| question.unicast);
    // What was asked, then the rest of the node's records, which save the
    // querier asking for a service's host and texts next.
    let (answers, additional): (Vec<Record>, Vec<Record>) =
        records.into_iter().partition(|record| {
            asked
                .iter()
                .any(|question| !mdns::answers(question, std::slice::from_ref(record)).is_empty())
        });
    let mut answers = answers;
    answers.extend(negative.iter().map(|(_, record)| record.clone()));
    let mut message = Message::response(answers, additional);
    if one_shot {
        message.id = query.id;
        message.questions = asked
            .into_iter()
            .chain(negative.iter().map(|(question, _)| *question))
            .cloned()
            .collect();
        for record in &mut message.answers {
            record.ttl = record.ttl.min(ONE_SHOT_TTL);
            // A one-shot querier doesn't read the cache-flush bit.
            record.flush = false;
        }
    }
    let to = if direct {
        from
    } else {
        SocketAddrV4::new(GROUP, PORT)
    };
    Some(Send {
        bytes: message.encode().ok()?,
        to,
        via,
    })
}

/// The announcements of the node's name, one out of each link it has an
/// address on, as RFC 6762 has a host make when its name or addresses
/// change (and again a second later). With `gone`, each says the name is
/// no longer there (a TTL of zero), as when announcing is turned off.
pub fn announcements(own: &Own, gone: bool) -> Vec<Send> {
    if own.name().is_none() {
        return Vec::new();
    }
    own.addresses
        .iter()
        .filter_map(|(address, _)| {
            let mut records: Vec<Record> = own.records(*address)?;
            if gone {
                for record in &mut records {
                    record.ttl = 0;
                }
            }
            Some(Send {
                bytes: Message::response(records, Vec::new()).encode().ok()?,
                to: SocketAddrV4::new(GROUP, PORT),
                via: *address,
            })
        })
        .collect()
}

/// The query that asks every host on the link where the node's address is
/// `via` for its services of `types`, if it announces any.
pub fn browse(types: &[String], via: Ipv4Addr) -> Option<Send> {
    if types.is_empty() {
        return None;
    }
    let questions = types
        .iter()
        .map(|r#type| Question {
            name: Service::listing(r#type),
            r#type: Type::Ptr,
            unicast: false,
        })
        .collect();
    Some(Send {
        bytes: Message::query(questions).encode().ok()?,
        to: SocketAddrV4::new(GROUP, PORT),
        via,
    })
}

/// The services of `types` that `bytes`, a response received from `from`,
/// names, with their host's addresses, or the sender's own address where
/// the response gave none.
pub fn heard(bytes: &[u8], from: SocketAddrV4, types: &[String]) -> Vec<Found> {
    let Ok(response) = Message::parse(bytes) else {
        return Vec::new();
    };
    if !response.response {
        return Vec::new();
    }
    let records: Vec<Record> = response
        .answers
        .into_iter()
        .chain(response.additional)
        .collect();
    types
        .iter()
        .flat_map(|r#type| mdns::found(r#type, &records))
        .map(|mut found| {
            if found.addresses.is_empty() {
                found.addresses.push(*from.ip());
            }
            found
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use mdns::{Data, Type};

    use super::*;

    fn own() -> Own {
        Own {
            hostname: Some("node-1".to_owned()),
            addresses: vec![
                (Ipv4Addr::new(10, 0, 2, 15), 24),
                (Ipv4Addr::new(192, 168, 7, 1), 24),
            ],
            services: Vec::new(),
        }
    }

    fn query(name: &str, unicast: bool, id: u16) -> Vec<u8> {
        let mut message = Message::query(vec![Question {
            name: name.to_owned(),
            r#type: Type::A,
            unicast,
        }]);
        message.id = id;
        message.encode().unwrap()
    }

    fn answered(send: &Send) -> Message {
        Message::parse(&send.bytes).unwrap()
    }

    #[test]
    fn a_query_for_the_name_is_answered_to_the_group_out_of_the_querier_s_link() {
        let from = SocketAddrV4::new(Ipv4Addr::new(192, 168, 7, 2), PORT);
        let send = reply(&query("NODE-1.local", false, 0), from, &own()).unwrap();
        assert_eq!(send.to, SocketAddrV4::new(GROUP, PORT));
        assert_eq!(send.via, Ipv4Addr::new(192, 168, 7, 1));
        let message = answered(&send);
        assert!(message.response);
        assert_eq!(message.answers.len(), 1);
        assert_eq!(
            message.answers[0].data,
            Data::A(Ipv4Addr::new(192, 168, 7, 1))
        );
        assert!(message.answers[0].flush);
    }

    /// Asked for an IPv6 address, which the node hasn't got, it says so at
    /// once: an NSEC of its name with only A in it, so the querier waits
    /// for nothing.
    #[test]
    fn a_question_for_a_type_the_name_hasnt_got_is_answered_no() {
        let from = SocketAddrV4::new(Ipv4Addr::new(192, 168, 7, 2), PORT);
        let mut message = Message::query(vec![Question {
            name: "node-1.local".to_owned(),
            r#type: Type::Other(28),
            unicast: false,
        }]);
        message.id = 0;
        let send = reply(&message.encode().unwrap(), from, &own()).unwrap();
        let answered = answered(&send);
        assert_eq!(answered.answers.len(), 1);
        let Data::Other(code, bytes) = &answered.answers[0].data else {
            panic!("not an NSEC: {:?}", answered.answers[0]);
        };
        assert_eq!(*code, mdns::NSEC);
        // node-1.local itself, then window 0, one byte, A's bit alone.
        assert!(bytes.ends_with(&[0, 1, 0x40]), "{bytes:?}");
        // A name it hasn't got stays unanswered.
        let mut other = Message::query(vec![Question {
            name: "else.local".to_owned(),
            r#type: Type::Other(28),
            unicast: false,
        }]);
        other.id = 0;
        assert!(reply(&other.encode().unwrap(), from, &own()).is_none());
    }

    #[test]
    fn a_one_shot_query_gets_its_id_and_question_back_directly() {
        let from = SocketAddrV4::new(Ipv4Addr::new(10, 0, 2, 9), 40000);
        let send = reply(&query("node-1.local", false, 77), from, &own()).unwrap();
        assert_eq!(send.to, from);
        let message = answered(&send);
        assert_eq!(message.id, 77);
        assert_eq!(message.questions.len(), 1);
        assert!(message.answers[0].ttl <= ONE_SHOT_TTL);
    }

    #[test]
    fn a_unicast_question_is_answered_directly() {
        let from = SocketAddrV4::new(Ipv4Addr::new(10, 0, 2, 9), PORT);
        assert_eq!(
            reply(&query("node-1.local", true, 0), from, &own())
                .unwrap()
                .to,
            from
        );
    }

    #[test]
    fn other_names_other_subnets_responses_and_no_hostname_get_nothing() {
        let from = SocketAddrV4::new(Ipv4Addr::new(10, 0, 2, 9), PORT);
        assert_eq!(reply(&query("node-2.local", false, 0), from, &own()), None);
        let stranger = SocketAddrV4::new(Ipv4Addr::new(172, 16, 0, 9), PORT);
        assert_eq!(
            reply(&query("node-1.local", false, 0), stranger, &own()),
            None
        );
        let response = Message::response(mdns::host("node-1.local", &[]), Vec::new());
        assert_eq!(reply(&response.encode().unwrap(), from, &own()), None);
        let quiet = Own {
            hostname: None,
            ..own()
        };
        assert_eq!(reply(&query("node-1.local", false, 0), from, &quiet), None);
        assert_eq!(reply(b"not a message", from, &own()), None);
    }

    #[test]
    fn announcements_go_out_of_each_link_and_say_when_the_name_goes() {
        let sends = announcements(&own(), false);
        assert_eq!(sends.len(), 2);
        assert_eq!(sends[1].via, Ipv4Addr::new(192, 168, 7, 1));
        assert_eq!(answered(&sends[1]).answers[0].ttl, mdns::HOST_TTL);
        let gone = announcements(&own(), true);
        assert!(gone.iter().all(|send| answered(send).answers[0].ttl == 0));
        assert!(announcements(&Own::default(), false).is_empty());
    }

    fn serving() -> Own {
        Own {
            services: vec![ServiceSettings {
                name: "node-1".to_owned(),
                r#type: "_node._tcp".to_owned(),
                port: 50000,
                text: vec!["key=ab12".to_owned()],
            }],
            ..own()
        }
    }

    #[test]
    fn a_browse_for_the_type_gets_the_service_with_its_host_alongside() {
        let from = SocketAddrV4::new(Ipv4Addr::new(192, 168, 7, 2), PORT);
        let query = Message::query(vec![Question {
            name: "_node._tcp.local".to_owned(),
            r#type: Type::Ptr,
            unicast: false,
        }]);
        let send = reply(&query.encode().unwrap(), from, &serving()).unwrap();
        let message = answered(&send);
        assert_eq!(message.answers.len(), 1);
        assert_eq!(
            message.answers[0].data,
            Data::Ptr("node-1._node._tcp.local".to_owned())
        );
        // What another node hears of it: the service, at the address facing it.
        let found = heard(
            &send.bytes,
            SocketAddrV4::new(send.via, PORT),
            &serving().types(),
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].service.instance, "node-1");
        assert_eq!(found[0].service.port, 50000);
        assert_eq!(found[0].service.text, ["key=ab12"]);
        assert_eq!(found[0].addresses, [Ipv4Addr::new(192, 168, 7, 1)]);
    }

    #[test]
    fn browsing_asks_for_each_type_and_hears_only_responses_of_them() {
        assert_eq!(browse(&[], Ipv4Addr::new(10, 0, 2, 15)), None);
        let types = serving().types();
        let send = browse(&types, Ipv4Addr::new(10, 0, 2, 15)).unwrap();
        let query = answered(&send);
        assert!(!query.response);
        assert_eq!(query.questions[0].name, "_node._tcp.local");
        assert_eq!(send.to, SocketAddrV4::new(GROUP, PORT));
        // A query is never taken for a response, and other types aren't heard.
        let from = SocketAddrV4::new(Ipv4Addr::new(10, 0, 2, 9), PORT);
        assert!(heard(&send.bytes, from, &types).is_empty());
        let other = vec!["_other._tcp".to_owned()];
        let announced = &announcements(&serving(), false)[0];
        assert!(heard(&announced.bytes, from, &other).is_empty());
        assert_eq!(heard(&announced.bytes, from, &types).len(), 1);
    }
}
