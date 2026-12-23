// SPDX-License-Identifier: MPL-2.0

//! Approving signs the configuration read in the review. Declining signs
//! a refusal of the same proposal. Both choices consume the preview,
//! including its authenticated connection and the proposal's address.

use std::time::Duration;

use host::{endpoint::Endpoint, proposal};
use serde::Serialize;
use tauri::{State, WebviewWindow};

use crate::{
    apply::signer_of,
    read::{Record, apart},
    requests::{Requests, Ticket},
    review::verify_node,
};

/// Owners have a few seconds each to give their verdicts.
const WAIT: Duration = Duration::from_secs(60);

/// A proposal is named by its record's address.
pub(crate) type Reviews = crate::review::Reviews<String, (Endpoint, proposal::Review)>;

#[derive(Serialize)]
pub struct Review {
    /// Generated from the edit held by this single-use handle.
    action: String,
    edit: String,
    parent: String,
    changes: Vec<String>,
    /// A fix already in the configuration can still be declined.
    anything: bool,
    /// Once declined, neither action is available.
    declined: bool,
    handle: Option<String>,
}

#[tauri::command]
pub async fn review(
    window: WebviewWindow,
    reviews: State<'_, Reviews>,
    node: String,
    address: String,
) -> Result<Review, String> {
    let window = window.label().to_owned();
    let reviews = reviews.inner().clone();
    apart(move || {
        let endpoint = host::nodes::resolve(Some(&node), None)?;
        let client = endpoint
            .connect_once(Some(WAIT))
            .map_err(|err| err.to_string())?;
        let preview = proposal::review(client, &address)?;
        operator_commands::check_action(preview.record())?;
        let declined = preview.declined();
        Ok(Review {
            action: preview.action().to_owned(),
            edit: preview.edit_digest(),
            parent: preview.parent_digest(),
            changes: preview.changes().to_vec(),
            anything: preview.changes_anything(),
            declined,
            handle: if declined {
                None
            } else {
                Some(reviews.hold(&window, &node, address, (endpoint, preview))?)
            },
        })
    })
    .await
}

#[derive(Serialize)]
pub struct Assessment {
    id: String,
    edit: Option<String>,
    parent: Option<String>,
    investigation: Mark,
    clarification: Option<Mark>,
    proposal: Mark,
    recovery: Mark,
    correction: Mark,
}

#[derive(Serialize)]
struct Mark {
    status: &'static str,
    text: String,
}

impl From<host::drill::Verdict> for Mark {
    fn from(verdict: host::drill::Verdict) -> Self {
        use host::drill::Verdict;
        Self {
            status: match verdict {
                Verdict::Pass => "pass",
                Verdict::Fail(_) => "fail",
                Verdict::Pending(_) => "pending",
                Verdict::Unscored => "unscored",
            },
            text: verdict.to_string(),
        }
    }
}

/// The practice note is local to the selected installation. Discovery
/// only reads published history. It never makes an admission receipt.
fn with_drill<T>(
    node: &str,
    read: impl FnOnce(&std::path::Path, &mut store::client::Client) -> Result<T, String>,
) -> Result<T, String> {
    let endpoint = host::nodes::resolve(Some(node), None)?;
    let (organization, filed) = host::nodes::find(node)?;
    let note = host::drill::Note::path(&organization, &filed.serial);
    verify_node(node, &endpoint)?;
    let mut client = endpoint
        .connect_once(Some(Duration::from_secs(10)))
        .map_err(|e| e.to_string())?;
    let result = read(&note, &mut client)?;
    verify_node(node, &endpoint)?;
    Ok(result)
}

#[tauri::command]
pub async fn resume_drill(node: String, run: String) -> Result<Option<Record>, String> {
    apart(move || {
        with_drill(&node, |note, client| {
            Ok(
                operator_commands::practice::resume(note, &run, client)?.map(|row| {
                    let address = row.key.to_string();
                    Record::of(row, address)
                }),
            )
        })
    })
    .await
}

impl From<operator_commands::practice::Assessment> for Assessment {
    fn from(result: operator_commands::practice::Assessment) -> Self {
        Self {
            id: result.id,
            edit: result.edit,
            parent: result.parent,
            investigation: result.grade.investigation.into(),
            clarification: result.grade.clarification.map(Into::into),
            proposal: result.grade.proposal.into(),
            recovery: result.grade.recovery.into(),
            correction: result.grade.correction.into(),
        }
    }
}

/// Like CLI grading, this is an explicit public history read. A lost
/// ticket in a live window must still fail its original receipt check.
#[tauri::command]
pub async fn grade_resumed(node: String, run: String, id: String) -> Result<Assessment, String> {
    apart(move || {
        with_drill(&node, |note, client| {
            operator_commands::practice::grade_resumed(note, &run, client, &id)
                .map(Assessment::from)
        })
    })
    .await
}

/// The window can select a ticket and a local run. The receipt supplies
/// the question and the answer supplies the investigation and edit.
#[tauri::command]
pub async fn grade_drill(
    window: WebviewWindow,
    requests: State<'_, Requests>,
    node: String,
    ticket: Ticket,
    run: String,
) -> Result<Assessment, String> {
    let window = window.label().to_owned();
    let requests = requests.inner().clone();
    apart(move || {
        let tracking = requests.lookup(&window, &node, &ticket, false)?;
        verify_node(&node, tracking.endpoint())?;
        let (organization, filed) = host::nodes::find(&node)?;
        let note = host::drill::Note::path(&organization, &filed.serial);
        let result = operator_commands::practice::tracked(&note, &run, &tracking)?;
        verify_node(&node, tracking.endpoint())?;
        drop(requests.lookup(&window, &node, &ticket, false)?);
        Ok(result.into())
    })
    .await
}

/// Returns the ID of the document set or removed.
#[tauri::command]
pub async fn approve(
    window: WebviewWindow,
    reviews: State<'_, Reviews>,
    node: String,
    address: String,
    handle: String,
) -> Result<String, String> {
    let window = window.label().to_owned();
    let reviews = reviews.inner().clone();
    apart(move || {
        let (endpoint, preview) = reviews.take(&window, &node, &address, &handle)?;
        verify_node(&node, &endpoint)?;
        preview.approve(
            Some(&signer_of(&node)?),
            operator_commands::check_assessment,
        )
    })
    .await
}

/// The stop belongs to the selected request. It consumes no proposal review.
#[tauri::command]
pub async fn cancel_investigation(node: String, request: String) -> Result<String, String> {
    apart(move || {
        let endpoint = host::nodes::resolve(Some(&node), None)?;
        let signer = signer_of(&node)?;
        verify_node(&node, &endpoint)?;
        operator_commands::cancel(&endpoint, Some(&signer), &request)
    })
    .await
}

/// Returns the address of the declined proposal.
#[tauri::command]
pub async fn decline(
    window: WebviewWindow,
    reviews: State<'_, Reviews>,
    node: String,
    address: String,
    handle: String,
) -> Result<String, String> {
    let window = window.label().to_owned();
    let reviews = reviews.inner().clone();
    apart(move || {
        let (endpoint, preview) = reviews.take(&window, &node, &address, &handle)?;
        verify_node(&node, &endpoint)?;
        let signer = signer_of(&node)?;
        operator_commands::decline_on(preview.into_client()?, Some(&signer), &address)
    })
    .await
}

/// Leaving the screen closes this preview without declining the proposal.
#[tauri::command]
pub async fn cancel_review(
    window: WebviewWindow,
    reviews: State<'_, Reviews>,
    node: String,
    address: String,
    handle: String,
) -> Result<(), String> {
    reviews
        .cancel(window.label(), node, address, handle)
        .await
}
