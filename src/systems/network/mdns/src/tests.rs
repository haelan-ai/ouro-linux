// SPDX-License-Identifier: MPL-2.0

//! mDNS messages, on the host.

use std::net::Ipv4Addr;

use super::*;

fn service() -> Service {
    Service {
        instance: "node-1".to_owned(),
        r#type: "_node._tcp".to_owned(),
        host: "node-1.local".to_owned(),
        port: 50000,
        text: vec!["key=ab12".to_owned()],
    }
}

const ADDRESS: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 109);

#[test]
fn a_query_reads_back_as_written() {
    let query = Message::query(vec![Question {
        name: Service::listing("_node._tcp"),
        r#type: Type::Ptr,
        unicast: true,
    }]);
    let bytes = query.encode().unwrap();
    // Header: ID 0, no flags, one question.
    assert_eq!(&bytes[..12], &[0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    assert_eq!(Message::parse(&bytes).unwrap(), query);
}

#[test]
fn a_service_reads_back_as_found() {
    let records = service().records(&[ADDRESS]);
    let response = Message::response(records[..1].to_vec(), records[1..].to_vec());
    let bytes = response.encode().unwrap();
    let parsed = Message::parse(&bytes).unwrap();
    assert_eq!(parsed, response);
    assert!(parsed.response);
    let all: Vec<Record> = parsed
        .answers
        .iter()
        .chain(&parsed.additional)
        .cloned()
        .collect();
    assert_eq!(
        found("_node._tcp", &all),
        [Found {
            service: service(),
            addresses: vec![ADDRESS],
            ttl: HOST_TTL,
        }]
    );
    // Another type finds nothing.
    assert!(found("_other._tcp", &all).is_empty());
}

#[test]
fn a_service_with_no_text_has_one_empty_text() {
    let mut service = service();
    service.text.clear();
    let records = service.records(&[]);
    let txt = records
        .iter()
        .find(|record| record.data.r#type() == Type::Txt)
        .unwrap();
    assert_eq!(txt.data, Data::Txt(vec![String::new()]));
    let found = found("_node._tcp", &records);
    assert!(found[0].service.text.is_empty());
    assert!(found[0].addresses.is_empty());
}

#[test]
fn questions_are_answered_by_name_and_type_ignoring_case() {
    let own = service().records(&[ADDRESS]);
    let ask = |name: &str, r#type| Question {
        name: name.to_owned(),
        r#type,
        unicast: false,
    };
    let pointers = answers(&ask("_NODE._tcp.local.", Type::Ptr), &own);
    assert_eq!(pointers.len(), 1);
    assert_eq!(
        pointers[0].data,
        Data::Ptr("node-1._node._tcp.local".to_owned())
    );
    assert_eq!(answers(&ask("Node-1.local", Type::A), &own).len(), 1);
    // Any type: the instance's SRV and TXT.
    assert_eq!(
        answers(&ask("node-1._node._tcp.local", Type::Any), &own).len(),
        2
    );
    assert!(answers(&ask("node-2.local", Type::A), &own).is_empty());
}

#[test]
fn a_host_answers_with_each_address_as_the_whole_set() {
    let records = host("node-1.local", &[ADDRESS, Ipv4Addr::new(10, 0, 0, 2)]);
    assert_eq!(records.len(), 2);
    assert!(
        records
            .iter()
            .all(|record| record.flush && record.ttl == HOST_TTL)
    );
}

#[test]
fn compressed_names_are_followed() {
    // A response naming `_node._tcp.local` in full, then pointing back at it
    // from the PTR's data, as responders compress names.
    let mut bytes = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
    let start = bytes.len() as u8;
    for label in ["_node", "_tcp", "local"] {
        bytes.push(label.len() as u8);
        bytes.extend_from_slice(label.as_bytes());
    }
    bytes.push(0);
    bytes.extend_from_slice(&[0, 12, 0, 1, 0, 0, 0x11, 0x94]); // PTR, IN, 4500 s
    let data = [6, b'n', b'o', b'd', b'e', b'-', b'1', 0xc0, start];
    bytes.extend_from_slice(&(data.len() as u16).to_be_bytes());
    bytes.extend_from_slice(&data);
    let message = Message::parse(&bytes).unwrap();
    assert_eq!(message.answers[0].name, "_node._tcp.local");
    assert_eq!(
        message.answers[0].data,
        Data::Ptr("node-1._node._tcp.local".to_owned())
    );
    assert_eq!(message.answers[0].ttl, OTHER_TTL);
}

#[test]
fn a_name_that_points_at_itself_is_refused() {
    let mut bytes = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    bytes.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1]);
    assert!(Message::parse(&bytes).unwrap_err().contains("loop"));
}

#[test]
fn cut_short_or_malformed_messages_are_refused_not_panicked_on() {
    let bytes = service()
        .records(&[ADDRESS])
        .into_iter()
        .fold(Message::default(), |mut message, record| {
            message.answers.push(record);
            message
        })
        .encode()
        .unwrap();
    for len in 0..bytes.len() {
        let _ = Message::parse(&bytes[..len]);
    }
    assert!(Message::parse(&bytes[..bytes.len() - 1]).is_err());
    // An A record of the wrong length.
    let mut wrong = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0];
    wrong.extend_from_slice(&[0, 1, 0, 1, 0, 0, 0, 120, 0, 3, 1, 2, 3]);
    assert!(Message::parse(&wrong).is_err());
}

#[test]
fn a_label_with_a_dot_is_escaped_and_survives() {
    let mut service = service();
    service.instance = "rack 1.slot 2".to_owned();
    assert_eq!(service.name(), "rack 1\\.slot 2._node._tcp.local");
    let records = service.records(&[]);
    let bytes = Message::response(records, Vec::new()).encode().unwrap();
    let parsed = Message::parse(&bytes).unwrap();
    assert_eq!(
        found("_node._tcp", &parsed.answers)[0].service.instance,
        "rack 1.slot 2"
    );
}

#[test]
fn names_too_long_are_refused_on_writing() {
    let mut service = service();
    service.instance = "x".repeat(64);
    assert!(
        Message::response(service.records(&[]), Vec::new())
            .encode()
            .unwrap_err()
            .contains("label")
    );
}
