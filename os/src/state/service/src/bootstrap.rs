// SPDX-License-Identifier: MPL-2.0

//! Two decisions precede the first request. Which declarations belong to
//! this installation? Which services can supply what those declarations
//! promise? The server carries the same inventory through both steps.

use std::sync::Arc;

use store::{SOCKET, Store, server};

use crate::{conditions, fail, release, trust};

/// A missing definition or invalid assignment stops the process before
/// it binds the socket. A later writer cannot supply the initial vocabulary.
pub(super) fn load() -> server::Production {
    let vocabulary = config::foundation::bootstrap()
        .unwrap_or_else(|why| fail(&format!("checking the release vocabulary failed: {why}")));
    server::Production::load(
        vocabulary,
        server::Roles {
            api: syscall::identity::users::API,
            console: syscall::identity::users::CONSOLE,
            restorer: syscall::identity::users::CONFIG,
        },
    )
    .unwrap_or_else(|why| fail(&format!("checking the installed programs failed: {why}")))
}

/// Attach the node's services to the store the server already admitted.
pub(super) fn services(
    store: Arc<Store>,
    programs: Arc<plugin::Inventory>,
) -> std::io::Result<server::Services> {
    // The service's own declaration bounds its in-memory measurements.
    match state_declaration(programs.programs())?.series {
        Some((window, points)) => store.bound_series(store::series::Bound {
            window: std::time::Duration::from_secs(window),
            points,
        }),
        None => eprintln!("state: its declaration bounds no series, so none is kept"),
    }
    let intake = config::intake::on_node(Arc::clone(&store)).map_err(std::io::Error::other)?;
    conditions::watch(Arc::clone(&store), programs);
    println!("state: serving the store on {SOCKET}");
    Ok(server::Services {
        intake,
        upgrade: Arc::new(release::Staging),
        install: Arc::new(release::Installing(store)),
        logs: std::path::PathBuf::from(journal::DIR),
        attestor: Arc::new(trust::Tpm),
        recovery: Arc::new(trust::Recovery),
    })
}

/// Only the built-in state program can describe these direct replies.
/// Check its declared outputs against the ones this server implements.
fn state_declaration(programs: &[plugin::Declaration]) -> std::io::Result<&plugin::Declaration> {
    let declaration = programs
        .iter()
        .find(|program| {
            program.name == "state"
                && program.user == syscall::identity::users::STATE
                && program.extension.is_none()
        })
        .ok_or_else(|| std::io::Error::other("the state service has no matching declaration"))?;
    if !server::direct_outputs(&declaration.serves) {
        return Err(std::io::Error::other(
            "the state service outputs differ from its declaration",
        ));
    }
    Ok(declaration)
}
