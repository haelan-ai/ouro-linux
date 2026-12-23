// SPDX-License-Identifier: MPL-2.0

//! Test program: serves a store on the developer's computer and keeps
//! changing it, so the dashboard has a store to follow before it can reach
//! a machine.
//!
//! Every second it takes one step through a cycle on `fixture.Input.v1`:
//! it updates records, holds one with a finalizer while deleting it, so
//! it sits in the deleting phase, then releases it and creates it again.

use std::{
    env, fs, io::ErrorKind, os::unix::net::UnixListener, path::PathBuf, process, sync::Arc, thread,
    time::Duration,
};

use store::{Collection, Key, Store, server};

const NAMESPACE: &str = "fixture";
const TYPE: &str = "fixture.Input.v1";
const FINALIZER: &str = "mirror";
const STEP: Duration = Duration::from_secs(1);

fn main() {
    let socket = env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| env::temp_dir().join("node-store.sock"));

    // A socket left by an earlier run would make binding fail.
    match fs::remove_file(&socket) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => fail(&format!(
            "removing the old {} failed: {err}",
            socket.display()
        )),
    }
    let listener = match UnixListener::bind(&socket) {
        Ok(listener) => listener,
        Err(err) => fail(&format!("listening on {} failed: {err}", socket.display())),
    };

    let store = Arc::new(Store::new());
    let served = Arc::clone(&store);
    thread::spawn(move || {
        if let Err(err) = server::serve(served, listener) {
            fail(&format!("serving failed: {err}"));
        }
    });

    println!("churn: serving a store on {}", socket.display());
    println!(
        "churn: in another terminal, run: cargo run -- console --node {} {NAMESPACE}/{TYPE}",
        socket.display()
    );
    if let Err(err) = churn(&store) {
        fail(&err.to_string());
    }
}

/// Changes the store forever, one step each second.
fn churn(store: &Store) -> store::Result<()> {
    let writer = store.writer();
    store.claim_described(
        writer,
        &[Collection::new(NAMESPACE, TYPE)],
        &const {
            config::schema::Described::new(
                TYPE,
                "raw bytes the churn tool keeps changing, to watch a console follow",
                &[],
            )
        }
        .published(&[], &[]),
    )?;
    let key = |id| Key::new(NAMESPACE, TYPE, id);
    let (greeting, farewell, numbers) = (key("greeting"), key("farewell"), key("numbers"));

    store.create(
        writer,
        greeting.clone(),
        store::Written::sent(b"hello".to_vec()),
    )?;
    store.create(
        writer,
        farewell.clone(),
        store::Written::sent(b"bye".to_vec()),
    )?;
    store.create(writer, numbers.clone(), store::Written::sent(vec![1, 2, 3]))?;
    println!("churn: created greeting, farewell and numbers");

    // Each step reads the version it changes, as any writer must.
    let version = |key: &Key| store.get(key).map_or(0, |record| record.version);
    for n in (1..=u8::MAX).cycle() {
        thread::sleep(STEP);
        store.update(
            writer,
            &greeting,
            version(&greeting),
            store::Written::sent(format!("hello {n}").into_bytes()),
        )?;
        println!("churn: updated greeting");

        thread::sleep(STEP);
        store.add_finalizer(&farewell, FINALIZER)?;
        store.delete(writer, &farewell, version(&farewell))?;
        println!("churn: deleted farewell, held by finalizer {FINALIZER}");

        thread::sleep(STEP);
        store.update(
            writer,
            &numbers,
            version(&numbers),
            store::Written::sent(vec![1, 2, 3, n]),
        )?;
        println!("churn: updated numbers");

        thread::sleep(STEP);
        store.remove_finalizer(&farewell, FINALIZER)?;
        println!("churn: released farewell, so it is gone");

        thread::sleep(STEP);
        store.create(
            writer,
            farewell.clone(),
            store::Written::sent(b"bye".to_vec()),
        )?;
        println!("churn: created farewell again");
    }
    Ok(())
}

fn fail(why: &str) -> ! {
    eprintln!("churn: {why}");
    process::exit(1)
}
