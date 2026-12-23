// SPDX-License-Identifier: MPL-2.0

//! The host saves the bytes and keeps an independent record of which
//! checkpoint it trusts. The next boot supplies the language and grants.
//! A checkpoint contains neither a credential nor a way to issue one.
use super::{Batch, Retention};
use crate::engine::{
    Origin, State,
    encoding::{Decoder, Encoding},
};
use crate::ring::sha256::sha256;
use crate::{Address, Change, Engine, Identity, Phase, Record, Refusal, Schema, Value, Writer};
use std::collections::BTreeSet;

const FORMAT: &str = "ouro.checkpoint.v1";

/// A complete private snapshot of one declared collection. Protect it
/// like the original records. A fingerprint authenticates nothing unless
/// its expected value comes from a trusted source.
pub struct Checkpoint(Vec<u8>);

impl Checkpoint {
    /// The host can save these bytes on its own durable medium.
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    /// Bind this exact collection and its contents, including private fields.
    pub fn digest(&self) -> [u8; 32] {
        sha256(&self.0)
    }
}

// Compare the full meaning of the contract, including indirect definitions.
// A stricter mask is safe. Separate the masks so an older writer can never
// make a field public by omitting its protection on the next boot.
pub(crate) struct Contract {
    meaning: [u8; 32],
    masks: BTreeSet<String>,
}

impl Contract {
    pub(crate) fn preserves(&self, old: &Self) -> bool {
        self.meaning == old.meaning && old.masks.is_subset(&self.masks)
    }
}

pub(crate) fn contract(state: &State, schema: &Schema) -> Contract {
    let mut description = schema.description_record();
    let mut masks = BTreeSet::new();
    if let Some(Value::Counters(counters)) = description.fields.get_mut("counters") {
        for (name, counter) in counters {
            if counter.sensitive {
                masks.insert(name.clone());
            }
            counter.sensitive = false;
        }
    }
    let mut language = Encoding::default();
    language.record(description);
    for term in state.language.meanings(schema) {
        language.record(term);
    }
    Contract {
        meaning: sha256(&language.0),
        masks,
    }
}

impl Engine {
    /// Export the complete collection to the trusted steward. Partial
    /// reader views cannot serve as recovery material. A pending cleanup
    /// must finish before its obligations can be left behind.
    pub fn checkpoint(&self, steward: &Identity, collection: &str) -> Result<Checkpoint, Refusal> {
        let state = &self.state;
        if !state.governs(Origin::Call(&[steward], None)) {
            return Err(Refusal::Denied);
        }
        let schema = state
            .language
            .schema(collection)
            .filter(|s| s.persists())
            .ok_or(Refusal::InvalidDefinition)?;
        let Contract { meaning, masks } = contract(state, schema);
        let mut out = Encoding::default();
        out.text(FORMAT);
        out.text(collection);
        out.0.extend(meaning);
        out.size(masks.len());
        for field in masks {
            out.text(&field);
        }
        let mut rows = Vec::new();
        for (key, row) in state
            .records
            .iter()
            .filter(|(key, _)| key.type_name == collection)
        {
            let status = state.status(key).ok_or(Refusal::InvalidRecord)?;
            if status.pending != 0 {
                return Err(Refusal::Pending);
            }
            if Retention::of(schema.persists(), status.phase == Phase::Withdrawn) == Retention::Keep
            {
                rows.push(row);
            }
        }
        out.size(rows.len());
        for row in rows {
            out.record(row.clone());
        }
        Ok(Checkpoint(out.0))
    }

    /// The current steward supplies the approved checkpoint. The current
    /// writer supplies its own authority to install the proposed reports.
    /// Repeating a recovery cannot undo a subsequent edit or removal.
    pub fn recover(
        &mut self,
        steward: &Identity,
        actor: &Identity,
        writer: &Writer,
        bytes: &[u8],
        expected: [u8; 32],
    ) -> Result<(), Refusal> {
        let change = Change::Recover {
            collection: writer.claim().collection.clone(),
            expected,
            received: sha256(bytes),
        };
        self.submit(Origin::Recovery([steward, actor], writer, bytes), change)
            .map(|_| ())
    }
}

pub(crate) fn decode(schema: &Schema, bytes: &[u8]) -> Option<Batch<Address, Record, Contract>> {
    let mut input = Decoder(bytes);
    if input.text()? != FORMAT || input.text()? != schema.type_name {
        return None;
    }
    let meaning = input.take(32)?.try_into().ok()?;
    let mut masks = BTreeSet::<String>::new();
    for _ in 0..input.size()? {
        let name = input.text()?;
        if masks.last().is_some_and(|last| last.as_str() >= name) {
            return None;
        }
        masks.insert(name.to_owned());
    }
    let mut batch = Batch::default();
    batch.describe(Contract { meaning, masks });
    let mut last = None;
    for _ in 0..input.size()? {
        let row = input.record()?;
        if row.address.type_name != schema.type_name
            || !row.address.valid()
            || last.as_ref().is_some_and(|address| address >= &row.address)
        {
            return None;
        }
        last = Some(row.address.clone());
        batch.insert(row.address.clone(), row);
    }
    input.0.is_empty().then_some(batch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Shape;

    #[test]
    fn reject_truncation_oversized_lengths_repeated_addresses_and_trailing_data() {
        let schema = Schema::new("garden.Tray.v1.state", "Seed count.")
            .field("seeds", Shape::Count)
            .exclusive()
            .persistent();
        let mut data = Encoding::default();
        data.text(FORMAT);
        data.text(&schema.type_name);
        data.0.extend([0; 32]);
        data.size(0);
        let size = data.0.len();
        data.size(1);
        let body = Record::new(Address::new(&schema.type_name, "a")).with("seeds", Value::Count(7));
        data.record(body.clone());
        assert!(decode(&schema, &data.0).is_some());
        for n in 0..data.0.len() {
            assert!(decode(&schema, &data.0[..n]).is_none());
        }
        let mut huge = data.0.clone();
        huge[size..size + 8].fill(255);
        assert!(decode(&schema, &huge).is_none());
        data.record(body);
        assert!(decode(&schema, &data.0).is_none());
        data.0[size..size + 8].copy_from_slice(&2u64.to_be_bytes());
        assert!(decode(&schema, &data.0).is_none());
    }
}
