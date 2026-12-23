// SPDX-License-Identifier: MPL-2.0

//! The app's backend: what the screens ask a node, answered through the
//! same library the command-line client uses, so a node is reached, checked
//! and read exactly as `ouro` does it. The screens only draw what these
//! commands return.

mod apply;
mod dictation;
mod drill;
mod navigation;
mod operator;
mod page;
mod read;
mod requests;
mod revert;
mod review;
mod unlock;
mod upgrade;
mod watch;

/// A handle number belongs to this run of the app. A fresh random suffix
/// keeps another window or a new launch from guessing an active handle.
fn nonce() -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = [0; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{:032x}", u128::from_ne_bytes(bytes)))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    use tauri::Manager;
    tauri::Builder::default()
        .manage(watch::Watching::default())
        .manage(requests::Requests::default())
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                window.state::<requests::Requests>().close(window.label());
            }
        })
        .manage(revert::Reverts::default())
        .manage(drill::Waiting::default())
        .manage(drill::Stops::default())
        .manage(operator::Reviews::default())
        .invoke_handler(tauri::generate_handler![
            read::nodes,
            read::locked,
            read::conditions,
            read::types,
            read::records,
            read::text,
            read::verify,
            read::in_force,
            read::kinds,
            read::schemas,
            read::series,
            navigation::navigate,
            page::lines,
            page::shown,
            apply::apply,
            revert::prepare_revert,
            revert::approve_revert,
            revert::cancel_revert,
            requests::intend,
            requests::resume_clarification,
            requests::cancel_clarification,
            requests::report,
            requests::forget_request,
            unlock::sealed,
            unlock::unlock,
            upgrade::stamped,
            upgrade::upgrade,
            upgrade::layers,
            watch::watch,
            dictation::dictation_languages,
            dictation::dictation_start,
            dictation::dictation_hear,
            dictation::dictation_stop,
            drill::drills,
            drill::practice,
            drill::drill_start,
            drill::prepare_drill_stop,
            drill::approve_drill_stop,
            drill::cancel_drill_stop,
            drill::drill_wait_stop,
            operator::review,
            operator::resume_drill,
            operator::grade_resumed,
            operator::grade_drill,
            operator::approve,
            operator::cancel_investigation,
            operator::decline,
            operator::cancel_review,
        ])
        .run(tauri::generate_context!())
        .expect("the app could not start");
}
