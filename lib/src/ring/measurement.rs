// SPDX-License-Identifier: MPL-2.0

//! A host is the program or platform starting Ouro. An image is the sequence of
//! bytes it supplies as the program to check. A digest is a compact fingerprint of
//! those bytes. Here the host supplies both the bytes and the expected
//! fingerprint. The check cannot establish who approved that expectation.
use super::{Refusal, sha256::sha256};

/// A match between the supplied bytes and the expected digest.
/// The host must establish which bytes run and which digest to trust.
///
/// ```compile_fail
/// let image = ouro::VerifiedImage([0; 32]);
/// ```
pub struct VerifiedImage([u8; 32]);

impl VerifiedImage {
    /// Compare the SHA-256 digest of the image with the value supplied by the host.
    pub fn check(bytes: &[u8], expected: [u8; 32]) -> Result<Self, Refusal> {
        let digest = sha256(bytes);
        if digest != expected {
            return Err(Refusal::ImageMismatch);
        }
        // Only this branch can construct the evidence that startup requires. The
        // public API has no constructor accepting an unchecked digest.
        Ok(Self(digest))
    }

    pub(crate) fn digest(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}
