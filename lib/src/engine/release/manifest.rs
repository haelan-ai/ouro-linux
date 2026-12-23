// SPDX-License-Identifier: MPL-2.0

//! The release measurement covers the image and the exact ordered
//! declarations. Lengths separate adjacent values, including empty ones.
//! A change to this encoding requires a new format version.
use super::Release;
use crate::engine::encoding::Encoding;
use crate::ring::sha256::sha256;
use crate::{Right, VerifiedImage};

impl Release {
    /// Measure a candidate on the approving host. The launching host must
    /// receive this expectation through a trusted channel.
    pub fn measure(&self, image: &VerifiedImage) -> [u8; 32] {
        let mut bytes = Encoding::default();
        // First bind the format and executable identity. The standard library is
        // compiled into the program. The rest of this encoding describes the extra
        // inputs supplied at launch.
        bytes.text("release.v4");
        bytes.text(&image.digest());
        // Preserve library boundaries. Two libraries in sequence and one combined
        // batch have different admission histories.
        bytes.size(self.libraries.len());
        for terms in &self.libraries {
            bytes.size(terms.len());
            for definition in terms {
                bytes.record(definition.record());
            }
        }
        bytes.size(self.schemas.len());
        for schema in &self.schemas {
            bytes.record(schema.description_record());
        }
        // Grant order contributes to the audit trail. Preserve the order in which
        // the host asks the Engine to apply these grants.
        bytes.size(self.participants.len());
        for (actor, grants) in &self.participants {
            bytes.text(actor);
            bytes.size(grants.len());
            for grant in grants {
                bytes.right(grant);
            }
        }
        sha256(&bytes.0)
    }
}

impl Encoding {
    // Include the operation as well as the address. Permission to see a value and
    // permission to operate on it must have distinct encodings.
    fn right(&mut self, right: &Right) {
        match right {
            Right::Claim(name) => {
                self.text("claim");
                self.text(name);
            }
            Right::Publish(key) => {
                self.text("publish");
                self.address(&key.address());
            }
            Right::Track(a) => {
                self.text("track");
                self.address(a);
            }
            Right::History(a) => {
                self.text("history");
                self.address(a);
            }
            Right::Remove(a) => {
                self.text("remove");
                self.address(a);
            }
            Right::Finalize(a) => {
                self.text("finalize");
                self.address(a);
            }
            Right::Operate(a) => {
                self.text("operate");
                self.address(a);
            }
            Right::See(a) => {
                self.text("see");
                self.address(a);
            }
            Right::Inspect(a) => {
                self.text("inspect");
                self.address(a);
            }
            Right::Sensitive(a, name) => {
                self.text("sensitive");
                self.address(a);
                self.text(name);
            }
            Right::Link(a, b) => {
                self.text("link");
                self.address(a);
                self.address(b);
            }
        }
    }
}
