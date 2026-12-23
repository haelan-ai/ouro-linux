// SPDX-License-Identifier: MPL-2.0

//! Translate a checked document into the language that both readers and
//! writers understand. Transport metadata stays in the original schema.
//! No permissions come from the spelling of a type.
use super::{Collection, Error, Result, Schema, TermKey, Value, standard};
use crate::described::{self, Kind};
use protocol::foundation::{
    Behavior,
    contract::{Binding, Contract, Meaning},
};
use protocol::record::Record;

impl Schema {
    pub(super) fn contract(
        &self,
        collection: &Collection,
        facet: Option<TermKey>,
    ) -> Result<Record<Contract>> {
        // The claim selected this operation before any fields were decoded.
        let behavior = match self.kind() {
            Kind::Config => Behavior::Configuration,
            Kind::Ask => Behavior::Request,
            Kind::State => Behavior::Observation,
            Kind::Secret => Behavior::Secret,
        };
        let ty = &collection.r#type;
        let fields = self
            .fields()
            .iter()
            .map(binding)
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| Error::Denied(format!("{collection}: invalid field binding")))?;
        Ok(Contract {
            description: self.description().to_owned(),
            behavior,
            facet,
            fields,
        }
        .describe(ty))
    }
}

fn binding(item: &Value) -> Option<Binding> {
    let text = |key| item.get(key).and_then(Value::as_str);
    let nature = |default: protocol::foundation::Key| match text("meaning") {
        None => Some(default.into()),
        Some(key) => TermKey::parse(key),
    };
    let meaning = match text("value") {
        Some(value) if value == standard::FACT.key.name => {
            Meaning::Fact(nature(standard::FACT.key)?)
        }
        Some(value) if value == standard::READING.key.name => {
            // Display text such as "ms" is not evidence of a quantity.
            // A versioned counter unit requires the complete count lineage.
            let unit = match text("unit-definition") {
                Some(key) => Some(TermKey::parse(key)?),
                None => None,
            };
            Meaning::Measurement {
                nature: nature(standard::READING.key)?,
                counter: unit.is_some(),
                unit,
            }
        }
        None if text("meaning").is_none() && text("unit-definition").is_none() => {
            Meaning::Unspecified
        }
        _ => return None,
    };
    Some(Binding {
        name: text("name")?.to_owned(),
        meaning,
        comparison: described::comparison(item),
    })
}
