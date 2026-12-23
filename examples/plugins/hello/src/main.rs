// SPDX-License-Identifier: MPL-2.0

//! The hello plugin: the smallest whole plugin.
//!
//! It owns the `hello` namespace and its one config kind, `Greeting`:
//!
//! ```yaml
//! api:
//!   namespace: hello
//!   kind: Greeting
//!   version: v1
//! spec:
//!   to: world
//! ```
//!
//! and publishes what it makes of it as `hello.Greeting.v1.state/default`:
//!
//! ```text
//! text=Hello, world!
//! source=hello/hello.Greeting.v1/default
//! ```
//!
//! Like every plugin, it is a controller: the runtime runs `reconcile`
//! whenever the config changes, and it writes only the types it claimed.

use std::{error::Error, path::Path};

use controller::Controller;
use hello::{GREETING_STATE, NAMESPACE, owner, state, to};
use store::{Collection, Key, SOCKET, client::Client};

struct Hello;

impl Controller for Hello {
    fn name(&self) -> &str {
        "hello"
    }

    /// Its config: what the owner reads.
    fn inputs(&self) -> Vec<Collection> {
        owner().inputs()
    }

    /// Its config kind, which only the intake writes.
    fn intents(&self) -> Vec<(Collection, String)> {
        owner().intents()
    }

    /// Its state's schema, so a client can tell what each field is, and
    /// its owner's own types'.
    fn described(&self) -> Vec<(Collection, String)> {
        let mut described = owner().described();
        described.push((
            Collection::new(NAMESPACE, GREETING_STATE),
            hello::GREETED.published(&[], &[]),
        ));
        described
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        let owner = owner();
        // Judge any proposals the intake routed here.
        owner.run(store, |_| Ok(()))?;
        // The applied config, and the state it calls for.
        let state = state(to(&owner.documents(store, |_| Ok(()))?).as_deref());
        let key = Key::new(NAMESPACE, GREETING_STATE, config::ONLY);
        match store.get(&key)? {
            None => drop(store.create(key, state)?),
            Some(published) if published.spec != state.to_bytes() => {
                drop(store.update(&key, published.version, state)?);
            }
            Some(_) => {}
        }
        Ok(())
    }
}

fn main() {
    controller::run(Hello, Path::new(SOCKET))
}
