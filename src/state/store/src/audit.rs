// SPDX-License-Identifier: MPL-2.0

//! Who has used the node, and what it refused, as records the store keeps
//! itself: state in `trust`, which anyone with `r:trust` reads.
//!
//! - `trust.Login.v1.state/<serial>`: a set of credentials, the first time
//!   it's used: `name`, a `permission=` line for each permission it holds,
//!   `first=` when, and `revoked=true` once a revocation names its serial.
//!   It isn't removed, so the list still shows who once had access.
//! - `trust.Refusal.v1.state/<hash>`: one for each caller, type and letter
//!   refused: `caller`, `type`, `letter`, a `held=` line for each permission
//!   the caller held, `count`, `first=` and `last=`; a repeat counts, never
//!   adds a record, so a caller that keeps trying can't fill the store. A
//!   fact the node's agent can read.

use crate::{Collection, Key, Store, Writer};

const NAMESPACE: &str = "trust";
pub const LOGIN: &str = "trust.Login.v1.state";
pub const REFUSAL: &str = "trust.Refusal.v1.state";
/// What a login is, as it publishes after its class: the store can't
/// reach config's `Described`, so config's tests hold this to it.
pub const LOGIN_SCHEMA: &str = concat!(
    "description: a set of credentials that has used the node, kept from its first use on, so the list still shows who once had access\n",
    "type: map\n",
    "fields:\n",
    "  - name: name\n",
    "    type: text\n",
    "    value: fact\n",
    "    description: the credentials' name\n",
    "  - name: permission\n",
    "    type: list\n",
    "    items:\n",
    "      type: text\n",
    "    value: fact\n",
    "    description: the permissions they hold\n",
    "  - name: first\n",
    "    type: integer\n",
    "    min: 0\n",
    "    max: 9223372036854775807\n",
    "    value: fact\n",
    "    description: when they were first used, in seconds since the Unix epoch\n",
    "  - name: revoked\n",
    "    type: bool\n",
    "    value: fact\n",
    "    description: true once a revocation names their serial\n",
);
/// What a refusal is, as [`LOGIN_SCHEMA`] is.
pub const REFUSAL_SCHEMA: &str = concat!(
    "description: \"what the node refused one caller: a type and letter, how often, first and last\"\n",
    "type: map\n",
    "fields:\n",
    "  - name: caller\n",
    "    type: text\n",
    "    value: fact\n",
    "    description: who was refused\n",
    "  - name: type\n",
    "    type: text\n",
    "    value: fact\n",
    "    description: the type it asked for\n",
    "  - name: letter\n",
    "    type: text\n",
    "    value: fact\n",
    "    description: the letter it lacked\n",
    "  - name: held\n",
    "    type: list\n",
    "    items:\n",
    "      type: text\n",
    "    value: fact\n",
    "    description: the permissions the caller held\n",
    "  - name: count\n",
    "    type: integer\n",
    "    min: 0\n",
    "    max: 9223372036854775807\n",
    "    value: fact\n",
    "    description: how many times\n",
    "  - name: first\n",
    "    type: integer\n",
    "    min: 0\n",
    "    max: 9223372036854775807\n",
    "    value: fact\n",
    "    description: the first time, in seconds since the Unix epoch\n",
    "  - name: last\n",
    "    type: integer\n",
    "    min: 0\n",
    "    max: 9223372036854775807\n",
    "    value: fact\n",
    "    description: the latest time, in seconds since the Unix epoch\n",
);

/// The store's own writer of the two: the one that claimed them, or a new
/// one claiming them now.
fn writer(store: &Store) -> Option<Writer> {
    if let Some(writer) = store.claimant(&Collection::new(NAMESPACE, LOGIN)) {
        return Some(writer);
    }
    let writer = store.writer();
    store
        .claim_unmarked_described(writer, &[Collection::new(NAMESPACE, LOGIN)], LOGIN_SCHEMA)
        .and_then(|()| {
            store.claim_unmarked_described(
                writer,
                &[Collection::new(NAMESPACE, REFUSAL)],
                REFUSAL_SCHEMA,
            )
        })
        .ok()
        .map(|()| writer)
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Records the credentials whose certificate's serial is `serial`, held by
/// `name` with `permissions`, the first time they're used; and that they're
/// revoked, if `revoked` says so of a serial.
pub fn login(store: &Store, serial: &str, name: &str, permissions: &[String]) {
    if serial.is_empty() {
        return;
    }
    let key = Key::new(NAMESPACE, LOGIN, serial);
    if store.get(&key).is_none()
        && let Some(writer) = writer(store)
    {
        // Its permissions a list, however many: one is a list of one.
        let spec = crate::door::values(
            vec![
                ("name".to_owned(), text(name)),
                ("permission".to_owned(), list(permissions)),
                ("first".to_owned(), text(&now().to_string())),
            ],
            Some("kernel".to_owned()),
        );
        let _ = store.create(writer, key, spec);
    }
    // And each login a revocation names, marked so.
    for revocation in store.list(&Collection::new(
        NAMESPACE,
        "trust.Revocation.v1.configuration",
    )) {
        let spec = String::from_utf8_lossy(&revocation.spec).into_owned();
        if let Some(serial) = spec
            .lines()
            .find_map(|line| line.trim().strip_prefix("serial: "))
        {
            revoked(store, serial.trim());
        }
    }
}

/// A text value.
fn text(value: &str) -> yaml::Value {
    yaml::Value::Scalar(value.to_owned())
}

/// A list of texts, of any length.
fn list(values: &[String]) -> yaml::Value {
    yaml::Value::List(values.iter().map(|value| text(value)).collect())
}

/// Marks the login whose serial is `serial` revoked, if there is one and it
/// isn't yet.
pub fn revoked(store: &Store, serial: &str) {
    let key = Key::new(NAMESPACE, LOGIN, serial);
    let Some(login) = store.get(&key) else { return };
    let mut read = crate::Read::of(&login.spec);
    if read.get("revoked") == Some("true") {
        return;
    }
    let Some(writer) = writer(store) else { return };
    read.set("revoked", "true".to_owned());
    let _ = store.update(writer, &key, login.version, crate::door::read(read));
}

/// Records that `caller`, holding `held`, was refused `letter` on `type`:
/// a new record the first time, a count after.
pub fn refused(store: &Store, caller: &str, r#type: &str, letter: char, held: &[String]) {
    let Some(writer) = writer(store) else { return };
    let id = release::hex(&protocol::sha256(
        format!("{caller}\n{type}\n{letter}").as_bytes(),
    ));
    let key = Key::new(NAMESPACE, REFUSAL, &id[..32]);
    let time = now();
    match store.get(&key) {
        Some(record) => {
            let mut read = crate::Read::of(&record.spec);
            let count: u64 = read
                .get("count")
                .and_then(|count| count.parse().ok())
                .unwrap_or(1);
            read.set("count", (count + 1).to_string());
            read.set("last", time.to_string());
            let _ = store.update(writer, &key, record.version, crate::door::read(read));
        }
        None => {
            let spec = crate::door::values(
                vec![
                    ("caller".to_owned(), text(caller)),
                    ("type".to_owned(), text(r#type)),
                    ("letter".to_owned(), text(&letter.to_string())),
                    ("held".to_owned(), list(held)),
                    ("count".to_owned(), text("1")),
                    ("first".to_owned(), text(&time.to_string())),
                    ("last".to_owned(), text(&time.to_string())),
                ],
                Some("kernel".to_owned()),
            );
            let _ = store.create(writer, key, spec);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A login and a refusal, with one permission or many, are written
    /// through the store's gate as their own schemas describe them: the
    /// store's described condition for trust stays met.
    #[test]
    fn logins_and_refusals_hold_to_their_schemas() {
        let store = Store::new();
        let many: Vec<String> = ["r", "apply", "power", "x:network.Reset"]
            .iter()
            .map(|p| (*p).to_owned())
            .collect();
        login(&store, "0a", "admin", &many);
        login(&store, "0b", "reader", &many[..1]);
        refused(
            &store,
            "reader",
            "network.Link.v1.configuration",
            'w',
            &many[..1],
        );
        refused(&store, "admin", "trust.Login.v1.state", 'w', &many);
        for (r#type, ids) in [(LOGIN, vec!["0a", "0b"]), (REFUSAL, Vec::new())] {
            let listed = store.list(&Collection::new(NAMESPACE, r#type));
            assert!(listed.len() >= ids.len().max(1), "{type}: {listed:?}");
        }
        let admin = store.get(&Key::new(NAMESPACE, LOGIN, "0a")).unwrap();
        let read = crate::Read::of(&admin.spec);
        assert_eq!(read.all("permission").count(), 4);
        let described = store
            .conditions(Some(NAMESPACE))
            .into_iter()
            .filter(|c| c.name == crate::DESCRIBED && !c.status)
            .collect::<Vec<_>>();
        assert!(described.is_empty(), "{described:?}");
    }

    #[test]
    fn a_login_is_kept_once_and_marked_revoked() {
        let store = Store::new();
        let held = ["r".to_owned()];
        login(&store, "0a1b", "ops", &held);
        login(&store, "0a1b", "ops", &held);
        let key = Key::new(NAMESPACE, LOGIN, "0a1b");
        let first = store.get(&key).unwrap();
        assert!(
            String::from_utf8_lossy(&first.spec)
                .starts_with("name: ops\npermission:\n  - r\nfirst: ")
        );
        revoked(&store, "0a1b");
        let spec = String::from_utf8_lossy(&store.get(&key).unwrap().spec).into_owned();
        assert!(spec.lines().any(|line| line == "revoked: true"), "{spec}");
        assert_eq!(store.list(&Collection::new(NAMESPACE, LOGIN)).len(), 1);
    }

    #[test]
    fn the_audit_schemas_pass_the_gate() {
        crate::described::check(LOGIN_SCHEMA, crate::described::Kind::State).unwrap();
        crate::described::check(REFUSAL_SCHEMA, crate::described::Kind::State).unwrap();
        let store = Store::new();
        login(&store, "0a", "admin", &["r".to_owned()]);
        for r#type in [LOGIN, REFUSAL] {
            let key = Key::new(NAMESPACE, &format!("{type}.schema"), "default");
            let spec = String::from_utf8(store.get(&key).unwrap().spec).unwrap();
            crate::described::published(&spec).unwrap();
        }
    }

    #[test]
    fn a_repeated_refusal_counts_and_adds_nothing() {
        let store = Store::new();
        let held = ["r:network".to_owned()];
        for _ in 0..3 {
            refused(&store, "ops", "time.Sync.v1.configuration", 'w', &held);
        }
        refused(&store, "ops", "time.Sync.v1.configuration", 'r', &held);
        let refusals = store.list(&Collection::new(NAMESPACE, REFUSAL));
        assert_eq!(refusals.len(), 2);
        assert!(refusals.iter().any(|record| {
            let spec = String::from_utf8_lossy(&record.spec);
            spec.contains("letter: w\n")
                && spec.contains("held:\n  - r:network\n")
                && spec.contains("count: 3\n")
        }));
    }
}
