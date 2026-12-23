// SPDX-License-Identifier: MPL-2.0

//! The published window owns references, never a second copy of the
//! history. A shared object leaves with its last visible change. Disk
//! segments and the checkpoint chain have their own lifetime.

use super::{
    BLOB, CHANGE, Chain, HISTORY, Hash, History, OBJECT, SHOWN, TREE, publish_change, put,
};
use protocol::history::Object;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use store::{
    Key,
    client::{Client, Error},
};

type Address = (&'static str, Hash);

#[derive(Default)]
pub(super) struct Window {
    visible: VecDeque<(Hash, BTreeSet<Address>)>,
    references: BTreeMap<Address, usize>,
}

impl Window {
    fn holds(&self, address: &Address) -> bool {
        self.references.contains_key(address)
    }

    // Include the incoming snapshot before testing reachability. A body
    // shared only by the two ends must never disappear between them.
    fn advance(
        &mut self,
        hash: Hash,
        keys: BTreeSet<Address>,
    ) -> Option<(Hash, BTreeSet<Address>)> {
        for key in &keys {
            *self.references.entry(*key).or_default() += 1;
        }
        self.visible.push_back((hash, keys));
        if self.visible.len() <= SHOWN {
            return None;
        }
        let (expired, mut keys) = self.visible.pop_front()?;
        keys.retain(|key| {
            let count = self.references.get_mut(key).expect("a visible object");
            *count -= 1;
            if *count != 0 {
                return false;
            }
            self.references.remove(key);
            true
        });
        Some((expired, keys))
    }

    pub(super) fn publish(
        &mut self,
        store: &mut Client,
        history: &History,
        hash: &Hash,
        chain: &Chain,
    ) -> Result<(), Error> {
        let Some(change) = history.change(hash) else {
            return Ok(());
        };
        let objects: BTreeMap<_, _> = history.snapshot_objects(hash).into_iter().collect();
        let mut keys = BTreeSet::new();
        let mut supply = |ty, id: Hash, body: &dyn Fn() -> String| -> Result<(), Error> {
            let address = (ty, id);
            if keys.insert(address) && !self.holds(&address) {
                put(
                    store,
                    Key::new(HISTORY, ty, &id.to_string()),
                    store::door::text(body()),
                )?;
            }
            Ok(())
        };
        for (&id, object) in &objects {
            supply(OBJECT, id, &|| {
                String::from_utf8(object.encode()).expect("objects encode as text")
            })?;
        }
        for id in [change.memory, change.observed].into_iter().flatten() {
            if let Some(body) = history.blob(&id) {
                supply(BLOB, id, &|| body.to_owned())?;
            }
        }
        if let Some(Object::Tree(entries)) = objects.get(&change.tree) {
            for &id in entries.values() {
                if let Some(body) = history.blob(&id) {
                    supply(BLOB, id, &|| body.to_owned())?;
                }
            }
            supply(TREE, change.tree, &|| {
                entries
                    .iter()
                    .map(|(address, blob)| format!("{address}={blob}\n"))
                    .collect()
            })?;
        }
        let first = self.visible.is_empty();
        if let Some((expired, retired)) = self.advance(*hash, keys) {
            let remove = |store: &mut Client, ty: &str, id: String| -> Result<(), Error> {
                let key = Key::new(HISTORY, ty, &id);
                if let Some(record) = store.get(&key)? {
                    store.delete(&key, record.version)?;
                }
                Ok(())
            };
            if let Some(change) = history.change(&expired) {
                remove(store, CHANGE, change.number.to_string())?;
            }
            let (oldest, _) = self.visible.front().expect("a nonempty window");
            publish_change(store, history, oldest, chain, true)?;
            for (ty, id) in retired {
                remove(store, ty, id.to_string())?;
            }
        }
        publish_change(store, history, hash, chain, first)
    }
}

#[test]
fn rotation_retires_only_the_last_reference_in_each_collection() {
    let mut window = Window::default();
    let shared = Hash([1; 32]);
    let ends = Hash([2; 32]);
    let initial = [
        (OBJECT, shared),
        (OBJECT, ends),
        (BLOB, shared),
        (TREE, ends),
    ];
    assert!(window.advance(Hash([0; 32]), initial.into()).is_none());
    for n in 1..SHOWN {
        assert!(
            window
                .advance(Hash([n as u8; 32]), [(OBJECT, shared)].into())
                .is_none()
        );
    }
    let (_, gone) = window
        .advance(Hash([100; 32]), [(OBJECT, ends)].into())
        .unwrap();
    assert_eq!(gone, [(BLOB, shared), (TREE, ends)].into());
    for n in 1..SHOWN {
        let (_, gone) = window
            .advance(Hash([n as u8; 32]), BTreeSet::new())
            .unwrap();
        assert_eq!(gone.contains(&(OBJECT, shared)), n == SHOWN - 1);
        assert_eq!(window.visible.len(), SHOWN);
    }
}
