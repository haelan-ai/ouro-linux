// SPDX-License-Identifier: MPL-2.0

//! A release arrives as metadata, a boot image and optional extensions.
//! Both installation and upgrade need the same files. They differ in
//! what makes those files visible and what counts as a completed request.
//!
//! Only the two receivers below can start an incoming transfer. They
//! consume it on completion, so no more chunks can follow publication.

mod incoming;
mod install;
mod upgrade;

use incoming::Incoming;
pub(super) use install::Installing;
pub(super) use upgrade::Staging;
