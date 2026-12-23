// SPDX-License-Identifier: MPL-2.0

//! Follow only relationships the calling reader could discover from
//! published data. A backward lookup must give exactly the same evidence
//! as following the original field. No raw journal or secret is a source.
use super::{Grant, Reader, Service, authority};
use crate::{
    Collection,
    api::store as wire,
    navigation::{self, Answer, Fields},
};
use protocol::client::navigation::hosted::{Direction, Edge, Point, Question};
use tonic::Status;

impl Service {
    pub(in crate::server) fn read_navigation(
        &self,
        grant: Option<&Grant>,
        asker: &str,
        request: wire::Navigation,
    ) -> Result<wire::NavigationPage, Status> {
        let invalid = || Status::invalid_argument("invalid navigation question");
        let question = request
            .question
            .and_then(wire::Question::checked)
            .ok_or_else(invalid)?;
        let after = match request.after {
            Some(token) => Some(
                token
                    .checked()
                    .filter(|p| p.offset > 0)
                    .ok_or_else(invalid)?,
            ),
            None => None,
        };
        if request.limit == 0 {
            return Err(invalid());
        }

        // One critical section covers both endpoints, the declarations,
        // the reader's credentials and the positions within masked lists.
        let collection = match &question.root {
            Point::Record(k) => k.collection(),
            Point::Collection(c) => c.clone(),
            Point::Condition { namespace, .. } => {
                Collection::new(namespace, &authority::conditions(namespace))
            }
        };
        let permitted = {
            let mut state = self.store.state();
            let reader = self.reader(&mut state, grant);
            reader
                .readable(&collection)
                .then(|| reader.edges(&question))
        };
        if permitted.is_none()
            && let Some(held) = grant
        {
            crate::audit::refused(&self.store, asker, &collection.r#type, 'r', held);
        }
        navigation::page(
            &question,
            permitted.unwrap_or_default(),
            after,
            request.limit,
        )
    }
}

impl Reader<'_> {
    fn readable(&self, collection: &Collection) -> bool {
        self.permits(collection) && !self.state.secrets.contains(collection)
    }

    fn present(&self, point: &Point) -> bool {
        match point {
            Point::Record(k) => {
                self.readable(&k.collection()) && self.state.records.get(k).is_some()
            }
            Point::Condition { namespace, name } => {
                self.permits(&Collection::new(
                    namespace,
                    &authority::conditions(namespace),
                )) && self
                    .state
                    .records
                    .judgments()
                    .any(|j| j.namespace == *namespace && j.name == *name)
            }
            Point::Collection(c) => {
                self.readable(c)
                    && (self.state.claims.contains_key(c)
                        || self.state.records.values().any(|r| r.key.is_in(c)))
            }
        }
    }

    fn fields_for(&self, collection: &Collection, direction: Direction) -> Fields {
        if !self.readable(collection) {
            return vec![];
        }
        let schema = self.state.published.schema(collection);
        let shape = schema.map_or_else(|| self.state.shape(collection), |s| s.navigation_shape());
        let observation = schema.is_none_or(|s| s.kind() == crate::described::Kind::State);
        navigation::fields(&shape, observation, direction)
    }

    fn edges(&self, question: &Question) -> Vec<Edge> {
        let reverse = matches!(
            question.direction,
            Direction::References | Direction::History
        );
        // The published change record can remain after the document
        // is gone. Asking for it still requires the document's own grant.
        if question.direction != Direction::History && !self.present(&question.root) {
            return vec![];
        }
        let mut answer = Answer::new(question);
        // Resolve each collection's declaration once per question. In
        // particular a history lookup can skip every unrelated payload.
        let mut fields = std::collections::BTreeMap::new();
        let mut visit = |record: &crate::Record| {
            let paths = fields
                .entry(record.key.collection())
                .or_insert_with_key(|c| self.fields_for(c, question.direction));
            if paths.is_empty() {
                return;
            }
            // Positions within lists have to come from the masked reading.
            let Some(visible) = self.record(record, None) else {
                return;
            };
            answer.record(&record.key, &visible.spec, paths);
        };
        if reverse {
            for r in self.state.records.values() {
                visit(r)
            }
        } else if let Point::Record(k) = &question.root
            && let Some(r) = self.state.records.get(k)
        {
            visit(r)
        }
        // A condition cites records, individual fields, collections or
        // other judgments. Keep these distinct and follow just one step.
        if question.direction != Direction::References
            && !matches!(question.root, Point::Condition { .. })
        {
            return answer.visible(|target| self.present(target));
        }
        for report in self.state.records.judgments() {
            let source = Point::Condition {
                namespace: report.namespace.clone(),
                name: report.name.clone(),
            };
            if !reverse && source != question.root {
                continue;
            }
            if let Some(report) = self.condition(report) {
                answer.condition(&source, &report.source);
            }
        }
        answer.visible(|target| self.present(target))
    }
}
