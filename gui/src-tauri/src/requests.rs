// SPDX-License-Identifier: MPL-2.0

//! A result ID can be used again after a restart. The window can display
//! its address, but the only way to follow a live answer is to present the
//! receipt for that particular admission. Keep that receipt in Rust.
//!
//! Start with `intend`. A watch event asks `report` for a new observation.
//! It can never send the original request again.

use std::{
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use host::requests::Tracking;
use serde::{Deserialize, Serialize};
use store::{Key, client::review::Handles};
use tauri::{State, WebviewWindow};

use crate::{
    apply::{document_of, signer_of},
    read::{Record, apart},
};

const SEND: Duration = Duration::from_secs(60);
const READ: Duration = Duration::from_secs(10);
const LIMIT: usize = 64;
const MISSING: &str = "This request is no longer tracked in this window.";
const UNAVAILABLE: &str = "The app cannot access its request receipts.";

/// Only the display address, initial history status and a local reference
/// cross into the window. All are checked against the original entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ticket {
    handle: String,
    result: String,
    id: String,
    awaiting_publication: bool,
}

struct Slot<T> {
    window: String,
    node: String,
    issued: OnceLock<(Ticket, T)>,
}

pub(crate) type Requests = Tickets<Tracking>;

#[derive(Clone)]
pub(crate) struct Tickets<T>(Arc<Mutex<Handles<Slot<T>>>>);

impl<T> Default for Tickets<T> {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Handles::default())))
    }
}

impl<T: Clone> Tickets<T> {
    /// Reserve room before asking the node to act. The lock is released
    /// while the call runs. A refusal or lost reply frees the slot without
    /// retrying. Closing this window also discards outstanding calls.
    fn start(
        &self,
        window: &str,
        node: &str,
        submit: impl FnOnce() -> Result<(Key, bool, T), String>,
    ) -> Result<Ticket, String> {
        let nonce = crate::nonce().map_err(|err| err.to_string())?;
        let number = {
            let mut held = self.0.lock().map_err(|_| UNAVAILABLE)?;
            if held.len() >= LIMIT {
                return Err("Close a tracked request before sending another.".to_owned());
            }
            held.insert(Slot {
                window: window.to_owned(),
                node: node.to_owned(),
                issued: OnceLock::new(),
            })
            .ok_or(UNAVAILABLE)?
        };
        let outcome = submit();
        let mut held = self.0.lock().map_err(|_| UNAVAILABLE)?;
        let (key, awaiting_publication, tracking) = outcome.inspect_err(|_| {
            held.take(number);
        })?;
        let ticket = Ticket {
            handle: format!("{number}.{nonce}"),
            result: key.r#type.clone(),
            id: key.id,
            awaiting_publication,
        };
        held.get(number)
            .ok_or("The node accepted this request after its window closed.")?
            .issued
            .set((ticket.clone(), tracking))
            .map_err(|_| UNAVAILABLE)?;
        Ok(ticket)
    }

    /// The window may ask repeatedly. Each answer still has to pass the
    /// node's disclosure check. No record contents are cached here.
    pub(crate) fn lookup(
        &self,
        window: &str,
        node: &str,
        ticket: &Ticket,
        forget: bool,
    ) -> Result<T, String> {
        let (id, _) = ticket.handle.split_once('.').ok_or(MISSING)?;
        let id = id.parse::<u64>().map_err(|_| MISSING)?;
        let mut held = self.0.lock().map_err(|_| UNAVAILABLE)?;
        let slot = held.get(id).ok_or(MISSING)?;
        let (issued, tracking) = slot.issued.get().ok_or(MISSING)?;
        if slot.window != window || slot.node != node || issued != ticket {
            return Err(MISSING.into());
        }
        let tracking = tracking.clone();
        if forget {
            held.take(id);
        }
        Ok(tracking)
    }

    pub(crate) fn close(&self, window: &str) {
        if let Ok(mut held) = self.0.lock() {
            held.retain(|slot| slot.window != window);
        }
    }
}

/// Resolve the selected installation, then submit a signed request once.
/// The shared client obtains the declared result binding from that node.
#[tauri::command]
pub async fn intend(
    window: WebviewWindow,
    requests: State<'_, Requests>,
    node: String,
    kind: String,
    spec: Vec<(String, String)>,
) -> Result<Ticket, String> {
    let window = window.label().to_owned();
    let requests = requests.inner().clone();
    apart(move || {
        requests.start(&window, &node, || {
            let document = document_of(&kind, &spec)?;
            let endpoint = host::nodes::resolve(Some(&node), None)?;
            let signer = signer_of(&node)?;
            let tracking = host::requests::submit(&endpoint, &document, &signer, SEND)
                .map_err(|err| err.to_string())?;
            Ok((
                tracking.result().clone(),
                tracking.awaiting_publication(),
                tracking,
            ))
        })
    })
    .await
}

/// The identity shown in the window. Compare it with a fresh read through
/// the same client used by the command line.
#[derive(Deserialize)]
pub struct QuestionTarget {
    request: String,
    investigation: String,
    agent: String,
    requester: String,
    question: String,
}

impl QuestionTarget {
    fn waiting<'a>(
        &'a self,
        endpoint: &'a host::endpoint::Endpoint,
    ) -> Result<operator_commands::WaitingQuestion<'a>, String> {
        operator_commands::waiting_question(endpoint, &self.request)?.matching(
            &self.investigation,
            &self.agent,
            &self.requester,
            &self.question,
        )
    }
}

/// A reply is a new signed Ask. Reserve a receipt slot before submission
/// and use the CLI library to bind the displayed question to its parent.
#[tauri::command]
pub async fn resume_clarification(
    window: WebviewWindow,
    requests: State<'_, Requests>,
    node: String,
    target: QuestionTarget,
    reply: String,
) -> Result<Ticket, String> {
    let window = window.label().to_owned();
    let requests = requests.inner().clone();
    apart(move || {
        requests.start(&window, &node, || {
            let endpoint = host::nodes::resolve(Some(&node), None)?;
            let signer = signer_of(&node)?;
            let waiting = target.waiting(&endpoint)?;
            crate::review::verify_node(&node, &endpoint)?;
            let tracking = waiting.reply(&signer, &reply)?;
            Ok((
                tracking.result().clone(),
                tracking.awaiting_publication(),
                tracking,
            ))
        })
    })
    .await
}

/// This command cannot fall through to stopping an active Ask.
#[tauri::command]
pub async fn cancel_clarification(node: String, target: QuestionTarget) -> Result<String, String> {
    apart(move || {
        let endpoint = host::nodes::resolve(Some(&node), None)?;
        let signer = signer_of(&node)?;
        let waiting = target.waiting(&endpoint)?;
        crate::review::verify_node(&node, &endpoint)?;
        waiting.cancel(&signer)
    })
    .await
}

/// An address can now point to a different machine. Resolve the name for
/// comparison only. The receipt owns the endpoint used for the actual read.
fn check_selection(node: &str, tracking: &Tracking) -> Result<(), String> {
    if &host::nodes::resolve(Some(node), None)? != tracking.endpoint() {
        return Err(format!(
            "The selected node {node} changed. The answer cannot be verified."
        ));
    }
    Ok(())
}

#[tauri::command]
pub async fn report(
    window: WebviewWindow,
    requests: State<'_, Requests>,
    node: String,
    ticket: Ticket,
) -> Result<Record, String> {
    let window = window.label().to_owned();
    let requests = requests.inner().clone();
    apart(move || {
        let tracking = requests.lookup(&window, &node, &ticket, false)?;
        check_selection(&node, &tracking)?;
        let record = tracking
            .report(READ)?
            .ok_or("The answer to this request is unavailable.")?;
        check_selection(&node, &tracking)?;
        // The person may have left the conversation while we waited.
        drop(requests.lookup(&window, &node, &ticket, false)?);
        let address = record.key.to_string();
        Ok(Record::of(record, address))
    })
    .await
}

/// Forgetting a local handle has no effect on work at the node.
#[tauri::command]
pub fn forget_request(
    window: WebviewWindow,
    requests: State<'_, Requests>,
    node: String,
    ticket: Ticket,
) -> Result<(), String> {
    requests
        .lookup(window.label(), &node, &ticket, true)
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(tickets: &Tickets<u64>, window: &str, admission: u64) -> Ticket {
        tickets
            .start(window, "north", || {
                Ok((Key::of("garden.Inspect.v1.result", "7"), true, admission))
            })
            .unwrap()
    }

    #[test]
    fn a_reused_address_keeps_distinct_admissions_even_while_history_waits() {
        let tickets = Tickets::default();
        let a = issue(&tickets, "main", 90);
        let b = issue(&tickets, "main", 91);
        assert_eq!(a.id, b.id);
        assert_ne!(a.handle, b.handle);
        assert!(a.awaiting_publication);
        assert_eq!(tickets.lookup("main", "north", &a, false), Ok(90));
        assert_eq!(tickets.lookup("main", "north", &a, true), Ok(90));
        assert!(tickets.lookup("main", "north", &a, false).is_err());
        assert_eq!(tickets.lookup("main", "north", &b, false), Ok(91));
    }

    #[test]
    fn a_forged_ticket_or_different_selection_cannot_read_or_forget_the_receipt() {
        let tickets = Tickets::default();
        let ticket = issue(&tickets, "main", 90);
        let mut changed = ticket.clone();
        changed.id = "8".into();
        let mut guessed = ticket.clone();
        guessed.handle.push('0');
        let mut swapped = ticket.clone();
        swapped.result.push_str(".other");
        let mut status = ticket.clone();
        status.awaiting_publication = false;
        for forget in [false, true] {
            assert!(tickets.lookup("main", "north", &changed, forget).is_err());
            assert!(tickets.lookup("main", "north", &guessed, forget).is_err());
            assert!(tickets.lookup("main", "north", &swapped, forget).is_err());
            assert!(tickets.lookup("main", "north", &status, forget).is_err());
            assert!(tickets.lookup("other", "north", &ticket, forget).is_err());
            assert!(tickets.lookup("main", "south", &ticket, forget).is_err());
        }
        assert_eq!(tickets.lookup("main", "north", &ticket, false), Ok(90));
    }

    #[test]
    fn the_last_slot_is_reserved_before_dispatch_and_a_lost_reply_never_retries() {
        let tickets = Tickets::default();
        for id in 1..LIMIT {
            issue(&tickets, "main", id as u64);
        }
        let mut attempts = 0;
        let lost = tickets.start("main", "north", || {
            attempts += 1;
            assert!(
                tickets
                    .start("main", "north", || panic!("sent while full"))
                    .is_err()
            );
            Err("reply lost".into())
        });
        assert_eq!(lost.unwrap_err(), "reply lost");
        assert_eq!(attempts, 1);
        issue(&tickets, "main", 90);
    }

    #[test]
    fn closing_one_window_does_not_hand_its_receipt_to_a_new_window() {
        let tickets = Tickets::default();
        let first = issue(&tickets, "main", 90);
        let second = issue(&tickets, "other", 91);
        tickets.close("main");
        issue(&tickets, "main", 92);
        assert!(tickets.lookup("main", "north", &first, false).is_err());
        assert_eq!(tickets.lookup("other", "north", &second, false), Ok(91));
    }

    #[test]
    fn an_answer_arriving_after_close_cannot_replace_a_new_request() {
        let tickets = Tickets::default();
        let mut replacement = None;
        let original = tickets.start("main", "north", || {
            tickets.close("main");
            replacement = Some(issue(&tickets, "main", 91));
            Ok((Key::of("garden.Inspect.v1.result", "7"), false, 90))
        });
        assert!(original.unwrap_err().contains("accepted"));
        assert_eq!(
            tickets.lookup("main", "north", &replacement.unwrap(), false),
            Ok(91)
        );
    }
}
