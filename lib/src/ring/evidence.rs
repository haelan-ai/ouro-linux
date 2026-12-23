// SPDX-License-Identifier: MPL-2.0

//! A reader can relate a disclosed observation to a claim. Neither
//! holding an old reading nor guessing an address supplies authority.

use crate::{Address, Assessment, Bearing, Evidence, Form, Ring, Statement, Value};

impl Ring<'_> {
    /// Read a declared statement or a reported measurement. Tracking is
    /// required because a version can reveal even an identical rewrite.
    /// Missing, hidden, recovered and expired inputs all give no reading.
    pub fn statement(&self, address: &Address, field: &str) -> Option<Statement> {
        let version = self.status(address)?.version;
        let value = self.scalar(address, field)?;
        let form = self.state.language.form(&address.type_name, field)?;
        Some(Statement {
            version,
            field: field.into(),
            form,
            value: value.clone(),
        })
    }

    /// Relate a claim to a reading of a record it references. The reader
    /// chooses the two fields and declares the bearing. The reference alone
    /// says nothing about what the original writer saw or believed.
    ///
    /// A successful comparison grants no permission to act. It cannot
    /// change a hypothesis into an observation.
    pub fn evidence(
        &self,
        claim: &Statement,
        observation: &Statement,
        bearing: Bearing,
    ) -> Option<Evidence> {
        if !self.admissible_pair(claim, observation) {
            return None;
        }
        Some(Evidence {
            claim: claim.clone(),
            observation: observation.clone(),
            bearing,
        })
    }

    /// Summarize the reader's supplied evidence for this exact claim.
    /// Recheck the editions, their visibility and the link on every use.
    /// No conclusion about hidden citations follows from this summary.
    pub fn assess(&self, claim: &Statement, citations: &[Evidence]) -> Assessment {
        citations
            .iter()
            .filter(|e| e.claim() == claim && self.admissible_pair(claim, e.observation()))
            .fold(Assessment::Unresolved, |result, e| {
                result.include(e.bearing())
            })
    }

    fn admissible_pair(&self, claim: &Statement, observation: &Statement) -> bool {
        // Neither a second assertion nor a competing explanation is a
        // measurement. Both ends must still be readable at the same versions.
        if !matches!(claim.form(), Form::Assertion | Form::Hypothesis)
            || observation.form() != Form::Observation
            || !self.current_statement(claim)
            || !self.current_statement(observation)
        {
            return false;
        }

        // Reuse ordinary projection so an undisclosed citation cannot
        // affect a visible result. Membership alone says nothing here.
        let Some(record) = self.state.records.get(claim.version().address()) else {
            return false;
        };
        self.project(record).fields().values().any(|field| {
            matches!(field, Value::References(links)
                if links.values().any(|to| to == observation.version().address()))
        })
    }

    fn current_statement(&self, statement: &Statement) -> bool {
        self.statement(statement.version().address(), statement.field())
            .as_ref()
            == Some(statement)
    }
}
