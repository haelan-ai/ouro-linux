// SPDX-License-Identifier: MPL-2.0

//! Test program: uses break-glass recovery as the console does. It fetches
//! the phrase once, as an admin would, then rotates it and fetches the new
//! one; tries a wrong one and the one rotated away, which must both be
//! refused, opens recovery with the rotated one, and tries it again, used,
//! which must no longer work. The new phrase it leaves for the host to
//! fetch over apid.

use std::{process, thread, time::Duration};

use store::{SOCKET, client::Client};

fn main() {
    let mut store = loop {
        match Client::connect(SOCKET) {
            Ok(store) => break store,
            Err(_) => thread::sleep(Duration::from_millis(100)),
        }
    };
    let note = store::Key::only("fixture.Phrase.v1");
    // Fetching runs as apid's user, as an admin over the API would; trying
    // the phrase runs as the console's, the only program the node lets try
    // one. The same program, declared twice: `recovery-fetch` hands the
    // phrase to `recovery` through the store.
    if std::env::args().nth(1).as_deref() == Some("fetch") {
        // A secret may be available before firmware selection is known.
        // Start this exercise only when this boot can admit the rotation.
        loop {
            match store.list(&config::persistence::slots()) {
                Ok(rows) => match config::persistence::observe(&rows) {
                    config::persistence::Access::Current(_) => break,
                    config::persistence::Access::Unknown => {
                        thread::sleep(Duration::from_millis(100))
                    }
                    config::persistence::Access::Trial(_) => {
                        fail("expected a committed first boot")
                    }
                },
                Err(err) => fail(&format!("reading the boot selection: {err}")),
            }
        }
        store.set_permissions(&["r:trust.Recovery", "x:trust.Rotation"]);
        let key = store::Key::only("trust.Recovery.v1.secret");
        let fetch = |store: &mut Client| loop {
            let fetched = store.fetch(&key).ok().flatten().and_then(|secret| {
                store::Read::of(&secret.spec)
                    .get("phrase")
                    .map(str::to_owned)
            });
            match fetched {
                Some(phrase) => break phrase,
                None => thread::sleep(Duration::from_millis(200)),
            }
        };
        let old = fetch(&mut store);
        // Rotated, as an admin who fears the written phrase was seen does.
        let rotation = "api:\n  namespace: trust\n  kind: Rotation\n  version: v1\n  facet: action\nspec:\n  secret: recovery\n";
        match store.apply(rotation) {
            Ok((true, _)) => {}
            Ok((false, verdicts)) => fail(&format!("the rotation was refused: {verdicts:?}")),
            Err(err) => fail(&format!("applying the rotation: {err}")),
        }
        let rotated = fetch(&mut store);
        if let Err(err) = store
            .claim_described(
                &[store::Collection::of("fixture.Phrase.v1")],
                &const { config::schema::Described::new("fixture.Phrase.v1", "the recovery phrase before and after a rotation, a line each, for the client to check", &[]) }.published(&[], &[]),
            )
            .and_then(|()| {
                store
                    .create(note, store::Written::sent(format!("{old}\n{rotated}").into_bytes()))
                    .map(drop)
            })
        {
            fail(&format!("handing the phrase over: {err}"));
        }
        loop {
            thread::park();
        }
    }
    let (old, phrase) = loop {
        match store.get(&note) {
            Ok(Some(note)) => {
                let text = String::from_utf8_lossy(&note.spec).into_owned();
                if let Some((old, rotated)) = text.split_once('\n') {
                    break (old.to_owned(), rotated.to_owned());
                }
                fail("the handed-over phrases aren't two lines");
            }
            _ => thread::sleep(Duration::from_millis(200)),
        }
    };
    match store.recover("0000-0000-0000-0000-0000-0000-0000-0000") {
        Err(err) => println!("recovery: a wrong phrase was refused: {err}"),
        Ok(_) => fail("a wrong phrase opened recovery"),
    }
    match store.recover(&old) {
        Err(_) => println!("recovery: after a rotation, the old phrase was refused"),
        Ok(_) => fail("the phrase rotated away opened recovery"),
    }
    if let Err(err) = store.recover(&phrase) {
        fail(&format!("the rotated phrase didn't open recovery: {err}"));
    }
    println!("recovery: the rotated phrase opened recovery");
    println!("recovery: the phrase opened recovery, and a new one waits to be fetched");
    match store.recover(&phrase) {
        Err(_) => println!("recovery: the used phrase no longer works"),
        Ok(_) => fail("the used phrase opened recovery again"),
    }
    loop {
        thread::park();
    }
}

fn fail(why: &str) -> ! {
    println!("recovery: failed: {why}");
    process::exit(1)
}
