// SPDX-License-Identifier: MPL-2.0

//! The person chooses a change in History. The client prepares the exact
//! documents needed to return to that configuration and remembers what
//! configuration it read. Only that plan can be approved from this preview.

use host::history::{self, Revert, Reverting};
use serde::Serialize;
use tauri::{State, WebviewWindow};

use crate::{
    apply::signer_of,
    read::apart,
    review::{Reviews, verify_node},
};

pub(crate) type Reverts = Reviews<u64, Revert>;

#[derive(Serialize)]
pub struct Preview {
    text: String,
    /// A node already at the requested configuration needs no signature.
    handle: Option<String>,
}

#[tauri::command]
pub async fn prepare_revert(
    window: WebviewWindow,
    reverts: State<'_, Reverts>,
    node: String,
    change: u64,
) -> Result<Preview, String> {
    let window = window.label().to_owned();
    let reverts = reverts.inner().clone();
    apart(move || {
        let endpoint = host::nodes::resolve(Some(&node), None)?;
        match history::prepare_revert(&endpoint, Some(change))? {
            Reverting::Already(target) => Ok(Preview {
                text: history::already(target),
                handle: None,
            }),
            Reverting::To(plan) => Ok(Preview {
                text: plan.preview(),
                handle: Some(reverts.hold(&window, &node, plan.target(), plan)?),
            }),
        }
    })
    .await
}

/// Taking the plan comes before every fallible step. If an answer is lost
/// the caller must read what is on the node before it can approve again.
#[tauri::command]
pub async fn approve_revert(
    window: WebviewWindow,
    reverts: State<'_, Reverts>,
    node: String,
    change: u64,
    handle: String,
) -> Result<String, String> {
    let window = window.label().to_owned();
    let reverts = reverts.inner().clone();
    apart(move || {
        let plan = reverts.take(&window, &node, &change, &handle)?;
        verify_node(&node, plan.endpoint())?;
        let signer = signer_of(&node)?;
        match plan.approve().apply(Some(&signer))? {
            None => Ok(history::APPLIED.to_owned()),
            Some(why) => Err(history::refused(&why, true)),
        }
    })
    .await
}

/// Closing a preview discards just that plan. It never reaches the node.
#[tauri::command]
pub async fn cancel_revert(
    window: WebviewWindow,
    reverts: State<'_, Reverts>,
    node: String,
    change: u64,
    handle: String,
) -> Result<(), String> {
    reverts.cancel(window.label(), node, change, handle).await
}
