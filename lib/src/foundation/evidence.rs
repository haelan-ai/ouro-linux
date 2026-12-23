// SPDX-License-Identifier: MPL-2.0

//! A sensor reports a low reading. A grower says the soil is dry and
//! suspects a blocked pipe. Those three statements can share a record.
//! Each has a different meaning. Evidence is the role a reading plays
//! when someone considers one of the grower's claims.
//!
//! Start at [Schema::statement](crate::Schema::statement) for declarations
//! and [Ring::statement](crate::Ring::statement) for live readings.

use super::{Behavior, Foundation, Key, Value, contract::Meaning, standard::terms};
use crate::Version;

/// What the publisher says this field represents. This is independent
/// of who can write the record or inspect the field.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Form {
    /// A report of something observed. The instrument might be wrong.
    Observation,
    /// A participant says something is so.
    Assertion,
    /// A possible explanation that could be tested.
    Hypothesis,
}

impl From<Form> for Key {
    fn from(form: Form) -> Key {
        match form {
            Form::Observation => terms::OBSERVATION,
            Form::Assertion => terms::ASSERTION,
            Form::Hypothesis => terms::HYPOTHESIS,
        }
        .key
        .into()
    }
}

impl Form {
    pub(super) fn from_root(root: &Key) -> Option<Self> {
        [Self::Observation, Self::Assertion, Self::Hypothesis]
            .into_iter()
            .find(|form| &Key::from(*form) == root)
    }
}

impl Foundation {
    // The catalog has already checked the unit of a measurement and the
    // ancestry of a refinement. A configured target can also have a unit.
    // Only a reported measurement can serve here as an observation.
    pub(crate) fn form(&self, ty: &str, field: &str) -> Option<Form> {
        let schema = self.schema(ty)?;
        match schema.role(field)? {
            Meaning::Statement(key) => Form::from_root(&self.catalog.nature(key)?),
            Meaning::Measurement { .. } if schema.behavior() == Some(Behavior::Observation) => {
                Some(Form::Observation)
            }
            _ => None,
        }
    }
}

/// A field the Ring disclosed at one specific revision. The version binds
/// both the Engine and address. Keeping a copy preserves what was seen then.
///
/// ```compile_fail
/// fn promote(mut report: ouro::Statement) {
///     report.form = ouro::Form::Observation;
/// }
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Statement {
    pub(crate) version: Version,
    pub(crate) field: String,
    pub(crate) form: Form,
    pub(crate) value: Value,
}

impl Statement {
    /// Which report supplied the value, even when a later report repeats it.
    pub fn version(&self) -> &Version {
        &self.version
    }
    /// Which field of that report.
    pub fn field(&self) -> &str {
        &self.field
    }
    /// The meaning resolved through the admitted vocabulary.
    pub fn form(&self) -> Form {
        self.form
    }
    /// The disclosed scalar at the time of the reading.
    pub fn value(&self) -> &Value {
        &self.value
    }
}

/// The reader's explicit interpretation of an observation for a claim.
/// A timestamp, a reference or the writer's identity cannot choose this.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Bearing {
    /// The reader finds this observation consistent with the claim.
    Supports,
    /// The reader sees a reason to question the claim.
    Challenges,
}

/// An observation related to one assertion or hypothesis in the reader's
/// evidence view. Only [Ring::evidence](crate::Ring::evidence) makes this pair.
/// The reader supplies its bearing. The Engine does not certify that judgment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Evidence {
    pub(crate) claim: Statement,
    pub(crate) observation: Statement,
    pub(crate) bearing: Bearing,
}

impl Evidence {
    /// The exact statement being considered.
    pub fn claim(&self) -> &Statement {
        &self.claim
    }
    /// The exact reading this reader cited.
    pub fn observation(&self) -> &Statement {
        &self.observation
    }
    /// How this reader interpreted the reading.
    pub fn bearing(&self) -> Bearing {
        self.bearing
    }
}

/// What the supplied, still usable citations say. This describes the
/// evidence available to a reader. Even unanimous support leaves the
/// original form of the statement intact.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Assessment {
    /// No usable citations were supplied.
    #[default]
    Unresolved,
    /// The available citations offer only support.
    Supported,
    /// The available citations raise only objections.
    Challenged,
    /// The reader has reasons on both sides.
    Conflicting,
}

impl Assessment {
    // One bit of information per side. A repeated citation has no extra weight.
    pub(crate) fn include(self, bearing: Bearing) -> Self {
        use Assessment::*;
        match (self, bearing) {
            (Unresolved | Supported, Bearing::Supports) => Supported,
            (Unresolved | Challenged, Bearing::Challenges) => Challenged,
            _ => Conflicting,
        }
    }
}
