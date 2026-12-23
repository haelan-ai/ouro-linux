// SPDX-License-Identifier: MPL-2.0

//! The same key can be assigned twice. Only the admission reply can tell
//! us which reservation the node issued for our request. Check the reply
//! against the declaration and the verdict before constructing a receipt.
use super::super::connection::Peer;
use super::{Client, Decision, Error, Failure, Result, Verdict, config_api, decode};
use crate::{
    Key, Record,
    api::store as wire,
    request::{Binding, Reservation},
};
use protocol::{
    client::connection::{Connection, Continuity},
    request::{Reply, Stage},
};
use std::io;

/// A checked admission and the verdicts the caller may display.
pub struct Acceptance {
    pub verdicts: Vec<Verdict>,
    pub receipt: Receipt,
}

#[derive(Clone, Eq, PartialEq)]
struct Work {
    request: Key,
    result: Key,
    admission: [u8; 16],
}

/// A client can retain this across connections. It cannot manufacture one
/// from an address or make the server disclose anything by presenting it.
#[derive(Clone, Eq, PartialEq)]
pub struct Receipt(Continuity<Peer, [u8; 16], Work>);

impl std::fmt::Debug for Receipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Receipt")
            .field("request", self.request())
            .field("result", self.result())
            .finish_non_exhaustive()
    }
}

impl Acceptance {
    pub(super) fn check(
        binding: &Binding,
        connection: &Connection<Peer, Option<[u8; 32]>>,
        mut reply: config_api::Applied,
    ) -> Result<Decision<Self, Vec<Verdict>>> {
        let invalid = || {
            Error::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                "the admission did not identify the declared request and its result",
            ))
        };
        let issued = reply.receipt.take();
        let pending = reply.awaiting_publication;
        let verdicts = match decode(reply)? {
            Decision::Refused(rows) if issued.is_none() => return Ok(Decision::Refused(rows)),
            Decision::Refused(_) => return Err(invalid()),
            Decision::Accepted(rows) | Decision::AwaitingPublication(rows) => rows,
        };
        let issued = issued
            .ok_or_else(invalid)?
            .candidate()
            .map_err(|_| invalid())?
            .ok_or_else(invalid)?;
        let expected = binding.accepted(&verdicts).map_err(|_| invalid())?;
        let request = Key::new(
            binding.request.namespace(),
            &binding.request.r#type,
            &expected.id,
        );
        if issued.request != request || issued.result != expected {
            return Err(invalid());
        }
        let work = Work {
            request,
            result: expected,
            admission: issued.admission,
        };
        let acceptance = Self {
            verdicts,
            receipt: Receipt(connection.bind(issued.engine, work)),
        };
        Ok(if pending {
            Decision::AwaitingPublication(acceptance)
        } else {
            Decision::Accepted(acceptance)
        })
    }
}

impl Receipt {
    /// Where the system accepted the question.
    pub fn request(&self) -> &Key {
        &self.0.work().request
    }

    /// Where the declaration places its answer.
    pub fn result(&self) -> &Key {
        &self.0.work().result
    }

    /// A fresh schema lookup may describe a different result collection.
    pub fn matches(&self, binding: &Binding) -> bool {
        let key = self.request();
        key.namespace() == binding.request.namespace()
            && key.r#type == binding.request.r#type
            && self.result() == &binding.key(&key.id)
    }

    fn pair(&self) -> wire::Reservation {
        Reservation {
            request: self.request().clone(),
            result: self.result().clone(),
            engine: *self.0.engine(),
            admission: self.0.work().admission,
        }
        .into()
    }

    fn query(&self, client: &Client) -> Result<wire::Reservation> {
        client
            .transport
            .checked(Some(self.0.peer()))
            .ok_or_else(|| {
                Error::Io(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "the connected peer did not issue this receipt",
                ))
            })?;
        Ok(self.pair())
    }

    pub(super) fn decode(&self, reply: wire::Observation) -> Result<Option<Observation>> {
        let invalid = || {
            Error::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                "the observation does not match the requested reservation",
            ))
        };
        if reply == wire::Observation::default() {
            return Ok(None);
        }
        if reply.reservation.as_ref() != Some(&self.pair()) {
            return Err(invalid());
        }
        let stage = Stage::from_label(&reply.stage).ok_or_else(invalid)?;
        let record = match (stage, reply.record) {
            (Stage::Reported(reported), Some(row))
                if row.key == Some(self.result().clone().into())
                    && row.phase == wire::Phase::Active as i32 =>
            {
                let record = Record::from(row);
                // A contradictory phase can never turn a failure into success.
                if crate::request::report(&record, true) != Some(reported) {
                    return Err(invalid());
                }
                Some(record)
            }
            (Stage::Waiting | Stage::Closed | Stage::Expired, None) => None,
            _ => return Err(invalid()),
        };
        Ok(Some(Observation { stage, record }))
    }
}

/// A single observation of a live reservation. Only a report can carry a
/// record. Its fields have passed through the ordinary disclosure policy.
#[derive(Debug)]
pub struct Observation {
    pub stage: Stage,
    pub record: Option<Record>,
}

impl Client {
    /// Submit one request. Keep the admission evidence from the very
    /// same reply. Looking it up afterward could select another request.
    /// A delegate presents the original caller's evidence as usual.
    pub fn submit_request(
        &mut self,
        documents: &str,
        binding: &Binding,
        on_behalf: Option<&crate::server::OnBehalf>,
    ) -> std::result::Result<Decision<Acceptance, Vec<Verdict>>, Failure<Error>> {
        let connection = self.transport.checked(None).ok_or_else(|| {
            Failure::NotSent(Error::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "tracking a request needs a protected socket or an authenticated node",
            )))
        })?;
        let prepared = match on_behalf {
            Some(caller) => self.delegated(documents, caller),
            None => self.prepare(config_api::ApplyRequest {
                documents: documents.to_owned(),
                ..Default::default()
            }),
        };
        self.dispatch(prepared, |reply| {
            Acceptance::check(binding, &connection, reply)
        })
    }

    /// A caller may execute a request and read the answer without having
    /// access to the question. This method reveals only the permitted
    /// result for this admission. It never discloses a joint stage.
    pub fn read_report(&mut self, receipt: &Receipt) -> Result<Option<(Reply, Record)>> {
        let mut store = self.store.clone();
        let pair = receipt.query(self)?;
        let found = self.call(async move { store.report(pair).await })?;
        let Some(row) = found.record else {
            return Ok(None);
        };
        if row.key != Some(receipt.result().clone().into())
            || row.phase != wire::Phase::Active as i32
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the report does not match this request",
            )
            .into());
        }
        let record = Record::from(row);
        if crate::Read::of(&record.spec).get("phase") == Some(crate::sensitive::MASK) {
            return Ok(None);
        }
        Ok(crate::request::report(&record, true).map(|reply| (reply, record)))
    }

    /// Read on the node that accepted this request. A missing or hidden
    /// reservation returns None. An interrupted read remains an error.
    pub fn outcome(&mut self, receipt: &Receipt) -> Result<Option<Observation>> {
        let mut store = self.store.clone();
        let pair = receipt.query(self)?;
        let reply = self.call(async move { store.outcome(pair).await })?;
        receipt.decode(reply)
    }
}
