// SPDX-License-Identifier: MPL-2.0

use super::*;

const MAC: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
const XID: u32 = 0x1234_5678;

/// The options of a message this library built, as (code, data) pairs.
fn options(message: &[u8]) -> Vec<(u8, Vec<u8>)> {
    let mut out = Vec::new();
    let mut rest = &message[HEADER + 4..];
    while let [code, tail @ ..] = rest {
        match *code {
            PAD => rest = tail,
            END => break,
            _ => {
                let len = tail[0] as usize;
                out.push((*code, tail[1..1 + len].to_vec()));
                rest = &tail[1 + len..];
            }
        }
    }
    out
}

#[test]
fn discover_asks_for_a_broadcast_reply() {
    let message = discover(XID, MAC, None);

    assert!(message.len() >= MIN_LEN);
    assert_eq!(&message[0..3], &[BOOTREQUEST, HTYPE_ETHERNET, 6]);
    assert_eq!(&message[4..8], &XID.to_be_bytes());
    assert_eq!(&message[10..12], &FLAG_BROADCAST.to_be_bytes());
    assert_eq!(&message[28..34], &MAC);
    assert_eq!(&message[HEADER..HEADER + 4], &MAGIC);
    assert_eq!(
        options(&message),
        [
            (MESSAGE_TYPE, vec![DISCOVER]),
            (
                PARAMETERS,
                vec![
                    SUBNET_MASK,
                    ROUTER,
                    DNS,
                    HOST_NAME,
                    DOMAIN_NAME,
                    NTP_SERVERS,
                    LEASE_TIME
                ]
            ),
        ]
    );
}

#[test]
fn request_names_the_address_and_the_server() {
    let message = request(
        XID,
        MAC,
        Ipv4Addr::new(10, 0, 2, 15),
        Ipv4Addr::new(10, 0, 2, 2),
        None,
    );
    assert_eq!(
        options(&message)[..3],
        [
            (MESSAGE_TYPE, vec![REQUEST]),
            (REQUESTED_ADDRESS, vec![10, 0, 2, 15]),
            (SERVER_ID, vec![10, 0, 2, 2]),
        ]
    );
}

/// A reply the way a server writes it.
fn server_reply(kind: u8, xid: u32) -> Vec<u8> {
    let mut out = vec![0; HEADER];
    out[0] = BOOTREPLY;
    out[1] = HTYPE_ETHERNET;
    out[2] = 6;
    out[4..8].copy_from_slice(&xid.to_be_bytes());
    out[16..20].copy_from_slice(&[10, 0, 2, 15]);
    out[28..34].copy_from_slice(&MAC);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&[MESSAGE_TYPE, 1, kind]);
    out.extend_from_slice(&[SERVER_ID, 4, 10, 0, 2, 2]);
    out.extend_from_slice(&[LEASE_TIME, 4, 0, 1, 0x51, 0x80]); // 86,400
    out.extend_from_slice(&[SUBNET_MASK, 4, 255, 255, 255, 0]);
    out.extend_from_slice(&[ROUTER, 4, 10, 0, 2, 2]);
    out.extend_from_slice(&[DNS, 8, 10, 0, 2, 3, 1, 1, 1, 1]);
    // Some servers end the name with a NUL, which isn't part of it.
    out.extend_from_slice(&[HOST_NAME, 6]);
    out.extend_from_slice(b"node1\0");
    out.extend_from_slice(&[NTP_SERVERS, 4, 10, 0, 2, 4]);
    out.extend_from_slice(&[DOMAIN_NAME, 8]);
    out.extend_from_slice(b"lan.test");
    out.extend_from_slice(&[PAD, PAD, END]);
    out
}

fn lease() -> Lease {
    Lease {
        address: Ipv4Addr::new(10, 0, 2, 15),
        prefix: 24,
        server: Ipv4Addr::new(10, 0, 2, 2),
        router: Some(Ipv4Addr::new(10, 0, 2, 2)),
        nameservers: vec![Ipv4Addr::new(10, 0, 2, 3), Ipv4Addr::new(1, 1, 1, 1)],
        time_servers: vec![Ipv4Addr::new(10, 0, 2, 4)],
        hostname: Some("node1".to_owned()),
        domain: Some("lan.test".to_owned()),
        seconds: 86_400,
    }
}

#[test]
fn offer_and_ack_carry_the_lease() {
    assert_eq!(
        reply(&server_reply(OFFER, XID), XID, MAC),
        Some(Reply::Offer(lease()))
    );
    assert_eq!(
        reply(&server_reply(ACK, XID), XID, MAC),
        Some(Reply::Ack(lease()))
    );
    assert_eq!(reply(&server_reply(NAK, XID), XID, MAC), Some(Reply::Nak));
}

#[test]
fn replies_for_someone_else_are_ignored() {
    assert_eq!(reply(&server_reply(OFFER, XID + 1), XID, MAC), None);
    assert_eq!(reply(&server_reply(OFFER, XID), XID, [0; 6]), None);
    // Our own request, as other clients' broadcasts arrive too.
    assert_eq!(reply(&discover(XID, MAC, None), XID, MAC), None);
}

#[test]
fn a_named_client_says_its_hostname() {
    let named = |message: &[u8]| {
        options(message)
            .into_iter()
            .find(|(code, _)| *code == HOST_NAME)
            .map(|(_, data)| data)
    };
    assert_eq!(
        named(&discover(XID, MAC, Some("node-1"))),
        Some(b"node-1".to_vec())
    );
    let address = Ipv4Addr::new(10, 0, 2, 15);
    let server = Ipv4Addr::new(10, 0, 2, 2);
    assert_eq!(
        named(&request(XID, MAC, address, server, Some("node-1"))),
        Some(b"node-1".to_vec())
    );
    // No name, or none that fits an option, says nothing.
    assert_eq!(named(&discover(XID, MAC, None)), None);
    assert_eq!(named(&discover(XID, MAC, Some(""))), None);
}

#[test]
fn malformed_replies_are_ignored() {
    let good = server_reply(ACK, XID);
    assert_eq!(reply(&good[..HEADER], XID, MAC), None);
    // An option that claims more data than there is.
    let mut cut = good[..HEADER + 4].to_vec();
    cut.extend_from_slice(&[MESSAGE_TYPE, 1, ACK, DNS, 200, 10]);
    assert_eq!(reply(&cut, XID, MAC), None);
}
