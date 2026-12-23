// SPDX-License-Identifier: MPL-2.0

//! The cluster system's carrier: the node's one way out to its members.
//!
//! For each member this node affirms and hasn't quarantined it keeps a
//! socket, `store::member_socket(<name>)`, and carries the store's calls a
//! program makes there to that member's api, as this node, over a session
//! pinned to the certificate the member attested over (`store::carry`).
//! The member holds each call to what this node's signed
//! `cluster.Member.v1.configuration` grants and what the program's own declaration
//! permits, both, and names the program in what it records. Besides the
//! members program, which attests, this is the only program holding the
//! node's key. Its courier passes envelopes on to members through those
//! same sockets (`courier`).

mod courier;

use std::{collections::BTreeMap, path::Path, process};

use cluster::{MEMBER, MEMBER_STATE, NAMESPACE, identity, reachable};
use config::Document;
use store::{
    Collection, MEMBERS_DIR, SOCKET,
    carry::{self, Carrier, Member},
    client::Client,
};

fn main() {
    let credentials = match identity::credentials() {
        Ok(credentials) => credentials,
        Err(why) => {
            println!("carrier: this node can't reach its members: {why}");
            process::exit(1)
        }
    };
    let inventory = plugin::Inventory::load().unwrap_or_else(|why| {
        println!("carrier: refusing the program inventory: {why}");
        process::exit(1)
    });
    let carrier = Carry { inventory };
    // Envelopes on to members, through the same sockets.
    courier::run();
    if let Err(err) = carry::serve_carry(carrier, credentials, Path::new(MEMBERS_DIR)) {
        println!("carrier: serving {MEMBERS_DIR} failed: {err}");
    }
    process::exit(1)
}

struct Carry {
    /// What each program may do, by its user: its declaration.
    inventory: plugin::Inventory,
}

impl Carrier for Carry {
    fn members(&self) -> Vec<Member> {
        match members() {
            Ok(members) => members,
            Err(why) => {
                println!("carrier: reading the members: {why}");
                Vec::new()
            }
        }
    }

    fn permissions(&self, caller: u32) -> Vec<String> {
        if caller == 0 {
            return vec![pki::ALL.to_owned()];
        }
        self.inventory
            .programs()
            .iter()
            .find(|declared| declared.user == caller)
            .map(|declared| declared.permissions.clone())
            .unwrap_or_default()
    }

    fn program(&self, caller: u32) -> String {
        self.inventory
            .programs()
            .iter()
            .find(|declared| declared.user == caller)
            .map(|declared| declared.name.clone())
            .unwrap_or_else(|| format!("user {caller}"))
    }
}

/// The members to reach, as this node's members program found them.
fn members() -> Result<Vec<Member>, String> {
    let mut store = Client::connect(SOCKET).map_err(|err| err.to_string())?;
    let states: BTreeMap<String, String> = store
        .list(&Collection::new(NAMESPACE, MEMBER_STATE))
        .map_err(|err| err.to_string())?
        .into_iter()
        .map(|state| {
            let spec = String::from_utf8_lossy(&state.spec).into_owned();
            (state.key.id, spec)
        })
        .collect();
    let documents: Vec<Document> = store
        .list(&Collection::new(NAMESPACE, MEMBER))
        .map_err(|err| err.to_string())?
        .iter()
        .filter_map(|record| Document::from_record(NAMESPACE, MEMBER, &record.spec))
        .collect();
    Ok(reachable(&states, &documents))
}
