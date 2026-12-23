// SPDX-License-Identifier: MPL-2.0

//! Fetching a model file over HTTPS, or plain HTTP: the `fetch` library's
//! GET, following redirects, which the network's fetch check shares, so
//! the check finds what a model's fetch would. What arrives is trusted
//! only once its SHA-256 matches the document's.

pub use ::controllers::fetch::{Body, fetch, open};
