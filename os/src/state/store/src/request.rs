// SPDX-License-Identifier: MPL-2.0

//! A request names its result. The admission pins both keys and the writer
//! for its entire lifetime. Replacing a claim cannot transfer an admission.

use super::{
    Collection, Error, Event, Key, Phase, Read, Record, Result, State, Store, Writer,
    configuration, names, published,
};
use std::time::{Duration, Instant};

mod reservation;
mod transition;
pub(super) use reservation::Identity;
pub use reservation::Reservation;
pub(crate) use reservation::numbered;
pub(crate) use transition::Transition;

/// The fields of a document that delegate execution, including nested
/// fields. The signer must hold each right when granting it. A delegate
/// can later ask for only the precise actions named by these same fields.
pub fn granted<'a>(
    shape: &yaml::Value,
    values: &'a [(String, yaml::Value)],
) -> impl Iterator<Item = (String, String)> + 'a {
    crate::links::marked(shape, crate::links::GRANTS)
        .into_iter()
        .filter(|(_, letter)| letter == "x")
        .flat_map(move |(way, _)| crate::links::at(values, &way))
}

/// The relationship visible to a reader of the request's published schema.
/// It locates records. It grants no access to either endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub request: Collection,
    pub result: Collection,
}

impl Binding {
    pub fn read(request: &Collection, schema: &[u8]) -> Option<Self> {
        let fields = Read::declaration(schema)?;
        if names::namespace(&request.r#type) != request.namespace()
            || !crate::links::is_type(&request.r#type)
            || fields.get("class")?.as_str()? != "intent"
        {
            return None;
        }
        fields.get("lifetime")?.as_str()?.parse::<u64>().ok()?;
        let ty = fields.get("result")?.as_str()?;
        valid_result(request, ty).then(|| Self {
            request: request.clone(),
            result: Collection::new(request.namespace(), ty),
        })
    }

    pub fn key(&self, id: &str) -> Key {
        Key::new(self.result.namespace(), &self.result.r#type, id)
    }

    /// Only an accepted verdict for this request identifies its reply.
    pub fn accepted(&self, verdicts: &[super::Verdict]) -> Result<Key> {
        if let Some(id) = protocol::client::submission::accepted_id(verdicts, &self.request.r#type)
        {
            return Ok(self.key(id));
        }
        Err(Error::Denied(format!(
            "no single accepted request ID for {}",
            self.request
        )))
    }
}

pub(super) fn valid_result(request: &Collection, ty: &str) -> bool {
    let Some((ns, _, _, facets)) = names::versioned(ty) else {
        return false;
    };
    ns == request.namespace()
        && names::is_reach(names::qualified_kind(ty))
        && ty != request.r#type
        && names::split(ty).1 != names::CONDITIONS
        && facets.is_none_or(|f| {
            names::is_namespace(f) && !f.split('.').any(|part| matches!(part, "schema" | "series"))
        })
}

use protocol::request::{Reply, Request, Stage};

// The server checks the owner's declaration before accepting a custom
// phase. The client can check a disclosed label for consistency with the
// reported stage, but cannot promote a custom label to success.
pub(crate) fn report(record: &Record, custom: bool) -> Option<Reply> {
    if record.phase != Phase::Active {
        return None;
    }
    match Read::of(&record.spec).get("phase")? {
        "running" => Some(Reply::Running),
        "done" => Some(Reply::Done),
        "failed" => Some(Reply::Failed),
        phase if custom && !phase.is_empty() => Some(Reply::Acknowledged),
        _ => None,
    }
}

pub(super) type Pending = Request<Key, Writer, Instant, Identity>;

impl State {
    fn reject_pair<T>(&mut self, request: &Collection, why: String) -> Result<T> {
        self.gated(
            request.namespace(),
            &[format!("{request}/*")],
            Err(Error::Denied(why)),
        )
    }

    pub(super) fn check_requests(
        &mut self,
        writer: Writer,
        collections: &[Collection],
        lifetime: Option<Duration>,
        schema: &published::Schema,
        roles: configuration::Bindings,
        allowed: impl Fn(&Collection) -> bool,
    ) -> Result<Vec<(Collection, Collection)>> {
        let mut pairs = Vec::new();
        for req in collections {
            if self.results.values().any(|v| v == req)
                || lifetime.is_none() && self.asked.keys().any(|k| k.is_in(req))
                || self.answers.keys().any(|k| k.is_in(req))
                || (lifetime.is_none() && self.results.contains_key(req))
            {
                return self
                    .reject_pair(req, format!("{req} already has another role in a request"));
            }
            if self.observer_of(req).is_some() {
                return self.reject_pair(
                    req,
                    format!("{req} reports on a configuration and must remain state"),
                );
            }
            if lifetime.is_none() {
                if let Some(ty) = schema.observed_by() {
                    let target = Collection::new(req.namespace(), ty);
                    // The owner and the observer may use separate connections.
                    // Both outputs must belong to the same program's grant.
                    if collections.len() != 1
                        || !crate::observation::valid_target(&req.r#type, ty)
                        || !allowed(&target)
                        || roles.role(req.namespace(), ty).is_some()
                        || self.secrets.contains(&target)
                        || self.intents.contains_key(&target)
                        || self.results.values().any(|v| v == &target)
                        || self.observer_of(&target).is_some_and(|other| other != req)
                    {
                        return self.reject_pair(
                            req,
                            format!("{req} cannot name {target} as its observation"),
                        );
                    }
                }
                continue;
            }
            let Some(ty) = schema.result() else {
                return self.reject_pair(
                    req,
                    format!("{req} has a lifetime and must declare its result"),
                );
            };
            let answer = Collection::new(req.namespace(), ty);
            if self.observer_of(&answer).is_some()
                || !valid_result(req, ty)
                || roles.role(req.namespace(), ty).is_some()
                || roles.role(req.namespace(), &req.r#type).is_some()
                || !allowed(&answer)
            {
                return self.reject_pair(req, format!("{req} cannot name {answer} as its result"));
            }
            if self.claims.get(&answer).is_some_and(|w| *w != writer)
                || self.secrets.contains(&answer)
                || self.intents.contains_key(&answer)
                || collections.contains(&answer)
                || self.claims.contains_key(req) && !matches!(self.intents.get(req), Some(Some(_)))
                || self
                    .results
                    .iter()
                    .chain(pairs.iter().map(|(k, v)| (k, v)))
                    .any(|(k, v)| (k == req) != (v == &answer))
                || self
                    .asked
                    .iter()
                    .any(|(k, p)| k.is_in(req) != p.result.is_in(&answer))
            {
                return self.reject_pair(
                    req,
                    format!("{req} and {answer} need one writer and an unambiguous pairing"),
                );
            }
            if schema.chats()
                && !self
                    .published
                    .schema(&answer)
                    .is_some_and(|s| s.holds("reply"))
            {
                let kind = &req.r#type;
                return self.reject_pair(
                    req,
                    format!("{kind} says chat: claim its answer, {ty}, first, with a reply field"),
                );
            }
            pairs.push((req.clone(), answer));
        }
        Ok(pairs)
    }

    pub(super) fn check_outputs(
        &mut self,
        writer: Writer,
        collections: &[Collection],
        schema: Option<&published::Schema>,
    ) -> Result<()> {
        for output in collections {
            if schema.is_none() && self.observer_of(output).is_some() {
                return self.reject_pair(
                    output,
                    format!("{output} reports on a configuration and must remain state"),
                );
            }
            if self.results.contains_key(output)
                || self.asked.keys().any(|k| k.is_in(output))
                || schema.is_none() && self.answers.keys().any(|k| k.is_in(output))
            {
                return self.reject_pair(output, format!("{output} has a request role already"));
            }
            let Some((request, _)) = self.results.iter().find(|(_, v)| *v == output) else {
                continue;
            };
            if self.claims.get(request) != Some(&writer) || schema.is_none() {
                return self.reject_pair(
                    output,
                    format!("{output} must be state claimed by the writer of {request}"),
                );
            }
            if self.published.schema(request).is_some_and(|s| s.chats())
                && !schema.is_some_and(|s| s.holds("reply"))
            {
                let kind = &request.r#type;
                return self.reject_pair(output, format!("{kind} says chat, so its answer keeps a reply field: add one to the answer's schema"));
            }
        }
        Ok(())
    }

    fn reservation(&self, key: &Key, lifetime: Duration) -> Result<Pending> {
        let request = key.collection();
        let output = &self.results[&request];
        let result = Key::new(output.namespace(), &output.r#type, &key.id);
        let until = Instant::now()
            .checked_add(lifetime)
            .ok_or_else(|| Error::Denied(format!("{key} has an unrepresentable deadline")))?;
        let writer = self
            .claims
            .get(&request)
            .copied()
            .ok_or_else(|| Error::Unclaimed(key.clone()))?;
        let generation = self
            .claims
            .generation(&request)
            .ok_or_else(|| Error::Unclaimed(key.clone()))?;
        let vacant = !self.records.contains_key(&result) && !self.answers.contains_key(&result);
        let pending = Request::reserve(key, result.clone(), writer, generation, until, vacant)
            .ok_or(Error::Exists(result))?;
        Ok(pending.identified(reservation::fresh()?))
    }

    pub(super) fn track_result(&mut self, event: &Event) {
        let (record, present) = match event {
            Event::Created(r) | Event::Updated(r) => (r, true),
            Event::Deleted(r) => (r, false),
            _ => return,
        };
        let Some(key) = self.answers.get(&record.key) else {
            return;
        };
        let pending = self
            .asked
            .get_mut(key)
            .expect("a reserved result has a request");
        // A later acquisition can reuse both the writer number and the
        // result address. Expiring the earlier request must leave that
        // later report alone, just as delegation must ignore it.
        let current = self
            .claims
            .current(&key.collection(), &pending.writer, pending.generation)
            && self.claims.get(&record.key.collection()) == Some(&pending.writer);
        let reply = report(
            record,
            self.published
                .schema(&record.key.collection())
                .is_some_and(|s| s.holds("phase")),
        );
        pending.observe(&record.key, present, current, reply);
    }

    fn current_request(&self, key: &Key, p: &Pending) -> bool {
        self.claims
            .current(&key.collection(), &p.writer, p.generation)
            && self.claims.get(&p.result.collection()) == Some(&p.writer)
    }

    pub(super) fn stage_at(&self, key: &Key, pending: &Pending, now: Instant) -> Stage {
        // A program can claim its input before registering the output.
        // No answer or delegation is available in that gap. Wait while
        // the original input claim remains live, then verify both ends.
        let owner = self
            .claims
            .current(&key.collection(), &pending.writer, pending.generation);
        match pending.stage(&now, owner) {
            Stage::Reported(_) if !pending.owns_result() || !self.current_request(key, pending) => {
                Stage::Closed
            }
            stage => stage,
        }
    }

    // Inspect the reservation and the answer under one lock. Looking up
    // only the output address could return a replacement writer's data.
    pub(super) fn response_at(&self, key: &Key, now: Instant) -> Result<Option<(Reply, Record)>> {
        let closed = || Error::Denied(format!("{key} has no live request"));
        let pending = self.asked.get(key).ok_or_else(closed)?;
        match self.stage_at(key, pending, now) {
            Stage::Waiting => Ok(None),
            Stage::Reported(reply) => {
                let record = self.records.get(&pending.result).ok_or_else(closed)?;
                Ok(Some((reply, record.clone())))
            }
            _ => Err(closed()),
        }
    }

    pub(super) fn delegated_at(
        &self,
        key: &Key,
        now: Instant,
        allowed: impl Fn(&Collection) -> bool,
    ) -> Option<&Record> {
        let p = self.asked.get(key)?;
        let request = key.collection();
        let result = p.result.collection();
        if !p.delegates(
            &now,
            self.current_request(key, p),
            allowed(&request),
            allowed(&result),
        ) {
            return None;
        }
        self.records.get(key)
    }
}

impl Store {
    /// Asks for the intent `key`, of an intent type, whose owner does it:
    /// the intake's, once it has checked who asks. Any other type is
    /// refused.
    pub fn ask(&self, key: Key, spec: Vec<u8>) -> Result<Record> {
        self.ask_with_result(key, spec).map(|(record, _)| record)
    }

    /// Returns the result key pinned by this admission, even if the owner reconnects.
    pub fn ask_with_result(&self, key: Key, spec: Vec<u8>) -> Result<(Record, Key)> {
        self.ask_reserved(key, spec)
            .map(|(record, reservation)| (record, reservation.result))
    }

    /// Reserve the answer and return evidence of this exact admission.
    /// Capture it before publishing the request. A second lookup by key
    /// could pick up another admission after expiry.
    pub(crate) fn ask_reserved(&self, key: Key, spec: Vec<u8>) -> Result<(Record, Reservation)> {
        self.state().reserve(key, spec)
    }
}

impl State {
    /// Keep the same lock from the last check of the caller's authority
    /// through publication of both indexes and the request.
    pub(crate) fn reserve(&mut self, key: Key, spec: Vec<u8>) -> Result<(Record, Reservation)> {
        let state = self;
        let Some(Some(lifetime)) = state.intents.get(&key.collection()).copied() else {
            return Err(Error::Denied(format!(
                "{} isn't an intent with a lifetime",
                key.collection()
            )));
        };
        if state.records.contains_key(&key) || state.asked.contains_key(&key) {
            return Err(Error::Exists(key));
        }
        let pending = state.reservation(&key, lifetime)?;
        let reservation = state.identify(&key, &pending)?;
        // The indexes and watcher delivery follow a successful installation
        // under the same lock. A refusal cannot leave a reserved answer.
        let event = state.records.ask(&key, spec)?;
        state
            .answers
            .insert(reservation.result.clone(), key.clone());
        state.asked.insert(key.clone(), pending);
        state.notify(event);
        Ok((state.records[&key].clone(), reservation))
    }
}

impl Store {
    /// Removes every intent whose lifetime is over, with its own result, and
    /// the intent `key` now, if given, as when its owner never answered.
    pub fn expire(&self, key: Option<&Key>) {
        Self::expire_in(&mut self.state(), key);
    }

    fn expire_in(state: &mut State, key: Option<&Key>) {
        let now = Instant::now();
        let over: Vec<Key> = state
            .asked
            .iter()
            .filter(|(asked, pending)| Some(*asked) == key || pending.until <= now)
            .map(|(asked, _)| asked.clone())
            .collect();
        for intent in over {
            let pending = &state.asked[&intent];
            let result = pending.result.clone();
            let owned = pending.owns_result().then(|| result.clone());
            let events = state
                .records
                .expire(std::iter::once(intent.clone()).chain(owned))
                .expect("reserved expiry");
            state.asked.remove(&intent);
            state.answers.remove(&result);
            for event in events {
                state.notify(event);
            }
        }
    }

    /// Read the first or a later answer only while its reservation holds.
    pub fn response(&self, key: &Key) -> Result<Option<(Reply, Record)>> {
        self.state().response_at(key, Instant::now())
    }

    /// A status record can share a result collection without belonging to a request.
    pub fn request_for(&self, result: &Key) -> Option<Key> {
        let state = self.state();
        let request = state.answers.get(result)?;
        let pending = state.asked.get(request)?;
        (pending.owns_result() && state.current_request(request, pending)).then(|| request.clone())
    }

    pub fn result_collection(&self, request: &Collection) -> Option<Collection> {
        self.state().results.get(request).cloned()
    }

    pub(super) fn delegated(
        &self,
        key: &Key,
        allowed: impl Fn(&Collection) -> bool,
    ) -> Option<Record> {
        let state = self.state();
        state.delegated_at(key, Instant::now(), allowed).cloned()
    }
}

#[cfg(test)]
mod tests;
