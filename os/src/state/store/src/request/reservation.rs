// SPDX-License-Identifier: MPL-2.0

//! A request address can be reused after its lifetime ends. A receipt
//! distinguishes those admissions, even when a new connection reaches
//! another engine with exactly the same addresses and revision numbers.
use super::{Collection, Error, Key, Pending, Record, Reply, Result, State, Store};
use std::{fs::File, io::Read, time::Instant};

pub(crate) type Identity = [u8; 16];

/// A receipt identifies work. It grants no permission to read it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reservation {
    pub(crate) request: Key,
    pub(crate) result: Key,
    pub(crate) engine: Identity,
    pub(crate) admission: Identity,
}

impl Reservation {
    /// The accepted address recorded in the history of this change.
    pub fn request(&self) -> &Key {
        &self.request
    }

    /// Space the intake must reserve in the history before asking an
    /// owner to act. The occurrence has fixed width whatever its value.
    pub fn id_len(seconds: u64, number: u64) -> usize {
        numbered_id(seconds, number, u128::MAX).len()
    }
}

// Wall clocks, writer numbers and revisions can all repeat on a new
// installation. Obtain independent 128-bit identities from the kernel.
// If it cannot supply them, refuse before writing either record.
pub(super) fn fresh() -> Result<Identity> {
    let mut id = [0; 16];
    File::open("/dev/urandom")
        .and_then(|mut random| random.read_exact(&mut id))
        .map_err(|err| Error::Denied(format!("cannot identify this reservation: {err}")))?;
    if id == [0; 16] {
        return Err(Error::Denied("empty reservation identity".into()));
    }
    Ok(id)
}

impl State {
    pub(super) fn identify(&mut self, key: &Key, pending: &Pending) -> Result<Reservation> {
        let engine = match self.request_engine {
            Some(engine) => engine,
            None => *self.request_engine.insert(fresh()?),
        };
        Ok(Reservation {
            request: key.clone(),
            result: pending.result.clone(),
            engine,
            admission: *pending.identity(),
        })
    }

    /// Check both indexes and identities while holding the same lock
    /// used for the read or the withdrawal that follows.
    pub(crate) fn matching(&self, receipt: &Reservation) -> Option<&Pending> {
        let pending = self.asked.get(&receipt.request)?;
        (self.request_engine == Some(receipt.engine)
            && pending.identity() == &receipt.admission
            && pending.result == receipt.result
            && self.answers.get(&receipt.result) == Some(&receipt.request)
            && self.records.contains_key(&receipt.request))
        .then_some(pending)
    }
}

/// A clock and counter can both repeat. The final component is public
/// and independent of the two identities used for a live reservation.
pub(crate) fn numbered(kind: &Collection, seconds: u64, number: u64) -> Result<Key> {
    let occurrence = u128::from_be_bytes(fresh()?);
    let id = numbered_id(seconds, number, occurrence);
    Ok(Key::new(kind.namespace(), &kind.r#type, &id))
}

fn numbered_id(seconds: u64, number: u64, occurrence: u128) -> String {
    format!("{seconds}.{number}.{occurrence:032x}")
}

impl Store {
    // A fixture for a restarted clock. Production uses Application::reserve.
    #[cfg(test)]
    pub fn ask_numbered(
        &self,
        kind: &Collection,
        seconds: u64,
        number: u64,
        spec: Vec<u8>,
    ) -> Result<Reservation> {
        let key = numbered(kind, seconds, number)?;
        self.ask_reserved(key, spec).map(|(_, receipt)| receipt)
    }

    /// Follow the first report for this admission while the intake waits.
    pub fn response_to(&self, receipt: &Reservation) -> Result<Option<(Reply, Record)>> {
        let state = self.state();
        if state.matching(receipt).is_none() {
            return Err(Error::Denied("the reservation has ended".into()));
        }
        state.response_at(&receipt.request, Instant::now())
    }

    /// A timeout may withdraw only the admission that started its timer.
    pub fn withdraw(&self, receipt: &Reservation) {
        let mut state = self.state();
        if state.matching(receipt).is_some() {
            Self::expire_in(&mut state, Some(&receipt.request));
        }
    }
}
