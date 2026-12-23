// SPDX-License-Identifier: MPL-2.0

//! Test program for the resolver: a DNS server on `127.0.0.54` that knows
//! one name, `node.test`, at `10.1.2.3`.
//!
//! The client points the resolver here and looks the name up the way any
//! program would, through the C library, so the check needs no internet.
//! Every other name is answered as unknown.

use std::{net::UdpSocket, process};

// `127.0.0.53` is the node's own resolver, which passes lookups on to
// this.
const ADDRESS: &str = "127.0.0.54:53";
const NAME: &str = "node.test";
const ANSWER: [u8; 4] = [10, 1, 2, 3];

// Record types and the Internet class.
const TYPE_A: u16 = 1;
const CLASS_IN: u16 = 1;

fn main() {
    let socket = match UdpSocket::bind(ADDRESS) {
        Ok(socket) => socket,
        Err(err) => {
            println!("nameserver: listening on {ADDRESS} failed: {err}");
            process::exit(1)
        }
    };
    println!("nameserver: answering for {NAME} on {ADDRESS}");

    let mut buf = [0; 512];
    loop {
        let Ok((len, from)) = socket.recv_from(&mut buf) else {
            continue;
        };
        if let Some(reply) = answer(&buf[..len]) {
            let _ = socket.send_to(&reply, from);
        }
    }
}

/// The reply to a query with one question, or `None` for anything else.
fn answer(query: &[u8]) -> Option<Vec<u8>> {
    // The 12-byte header: ID, flags, then the counts of questions,
    // answers, authority and additional records.
    if query.len() < 12 || u16::from_be_bytes([query[4], query[5]]) != 1 {
        return None;
    }

    // The question: the name as length-prefixed labels, ended by a zero,
    // then its type and class.
    let mut labels = Vec::new();
    let mut at = 12;
    loop {
        let len = *query.get(at)? as usize;
        at += 1;
        if len == 0 {
            break;
        }
        labels.push(String::from_utf8_lossy(query.get(at..at + len)?).to_lowercase());
        at += len;
    }
    let r#type = u16::from_be_bytes([*query.get(at)?, *query.get(at + 1)?]);
    let class = u16::from_be_bytes([*query.get(at + 2)?, *query.get(at + 3)?]);
    let question = &query[12..at + 4];

    let known = labels.join(".") == NAME;
    let answers = u16::from(known && r#type == TYPE_A && class == CLASS_IN);

    let mut reply = Vec::with_capacity(64);
    reply.extend_from_slice(&query[0..2]); // the query's ID
    // A response, recursion desired and available; for an unknown name,
    // "no such name". A known name with no record of the type asked for,
    // such as IPv6, has no answers and no error.
    let rcode = if known { 0 } else { 3 };
    reply.extend_from_slice(&[0x81, 0x80 | rcode]);
    reply.extend_from_slice(&1u16.to_be_bytes());
    reply.extend_from_slice(&answers.to_be_bytes());
    reply.extend_from_slice(&[0, 0, 0, 0]);
    reply.extend_from_slice(question);
    if answers == 1 {
        // The name, as a pointer back to the question's at byte 12.
        reply.extend_from_slice(&[0xc0, 12]);
        reply.extend_from_slice(&TYPE_A.to_be_bytes());
        reply.extend_from_slice(&CLASS_IN.to_be_bytes());
        reply.extend_from_slice(&60u32.to_be_bytes()); // seconds to keep it
        reply.extend_from_slice(&4u16.to_be_bytes());
        reply.extend_from_slice(&ANSWER);
    }
    Some(reply)
}
