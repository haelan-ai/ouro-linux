// SPDX-License-Identifier: MPL-2.0

//! A request reserves one result address until a deadline. The writer
//! who accepted the work can acknowledge it, complete it or refuse it.
//! A new holder of the same name cannot continue a former delegation.

/// An owner's report about a request. Running acknowledges receipt.
/// Only completion or failure settles the outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The owner is working on this request.
    Running,
    /// An owner-specific acknowledgment carries no delegation. An
    /// inspector can later settle the request with success or failure.
    Acknowledged,
    /// The owner reported success.
    Done,
    /// The owner reported failure.
    Failed,
}

impl Reply {
    /// Only an explicit success or failure settles the work. Receipt and
    /// owner-specific acknowledgments can still be followed by either.
    pub fn settled(self) -> bool {
        matches!(self, Self::Done | Self::Failed)
    }
}

/// The state of one reservation. Closed means the evidence was lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// No report from the owner yet.
    Waiting,
    /// One acknowledged or settled outcome.
    Reported(Reply),
    /// Revoked, withdrawn, missing or contradictory evidence.
    Closed,
    /// The deadline has passed.
    Expired,
}

impl Stage {
    /// The public spelling of a stage. Owner-specific details remain in
    /// the result record. Only an explicit success is called done.
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Reported(Reply::Running) => "running",
            Self::Reported(Reply::Acknowledged) => "acknowledged",
            Self::Reported(Reply::Done) => "done",
            Self::Reported(Reply::Failed) => "failed",
            Self::Closed => "closed",
            Self::Expired => "expired",
        }
    }

    /// Reject unrecognized stages. A missing answer has no label.
    pub fn from_label(label: &str) -> Option<Self> {
        [
            Self::Waiting,
            Self::Reported(Reply::Running),
            Self::Reported(Reply::Acknowledged),
            Self::Reported(Reply::Done),
            Self::Reported(Reply::Failed),
            Self::Closed,
            Self::Expired,
        ]
        .into_iter()
        .find(|stage| stage.label() == label)
    }
}

/// The two addresses and the current owner must be established at
/// admission. The deadline uses the host's monotonic time domain.
/// A host that can reuse an address can attach an identity to this
/// particular admission with [Request::identified].
#[derive(Clone, Debug)]
pub struct Request<K, W, T, I = ()> {
    /// Pinned result destination.
    pub result: K,
    /// The responsible writer.
    pub writer: W,
    /// The acquisition, even if that writer leaves and returns.
    pub generation: u64,
    /// The first instant beyond this reservation.
    pub until: T,
    identity: I,
    stage: Stage,
    owned: bool,
}

impl<K: Eq, W: Eq, T: Ord> Request<K, W, T> {
    /// Only a distinct, vacant, unreserved destination can be used.
    pub fn reserve(
        input: &K,
        result: K,
        writer: W,
        generation: u64,
        until: T,
        vacant: bool,
    ) -> Option<Self> {
        (vacant && input != &result).then_some(Self {
            result,
            writer,
            generation,
            until,
            identity: (),
            stage: Stage::Waiting,
            owned: false,
        })
    }

    /// Bind the reservation to the host's evidence for this admission.
    /// The host must choose a distinct identity each time it reuses a key.
    pub fn identified<I>(self, identity: I) -> Request<K, W, T, I> {
        Request {
            result: self.result,
            writer: self.writer,
            generation: self.generation,
            until: self.until,
            identity,
            stage: self.stage,
            owned: self.owned,
        }
    }
}

impl<K: Eq, W: Eq, T: Ord, I> Request<K, W, T, I> {
    /// The admission stays the same as the owner reports progress.
    pub fn identity(&self) -> &I {
        &self.identity
    }

    /// Who can still speak for the work? Reacquisition is a new turn.
    pub fn current(&self, writer: &W, generation: u64) -> bool {
        self.writer == *writer && self.generation == generation
    }

    /// Inspect the reservation against evidence from the same snapshot.
    pub fn stage(&self, now: &T, current: bool) -> Stage {
        if now >= &self.until {
            Stage::Expired
        } else if !current {
            Stage::Closed
        } else {
            self.stage
        }
    }

    /// Only a live acknowledgment can support acting for the requester.
    /// Permission to use both endpoints is checked on every use.
    pub fn delegates(&self, now: &T, current: bool, input: bool, output: bool) -> bool {
        input && output && self.stage(now, current) == Stage::Reported(Reply::Running)
    }

    /// A host can publish a report at a reserved address after the writer
    /// has changed. It is then an unrelated report, even for cleanup.
    pub fn owns_result(&self) -> bool {
        self.owned
    }

    /// Check a proposed transition before a strict host commits the record.
    pub fn accepts(&self, key: &K, now: &T, current: bool, reply: Reply) -> bool {
        *key == self.result && Self::permits(self.stage(now, current), reply)
    }

    fn permits(stage: Stage, reply: Reply) -> bool {
        match stage {
            Stage::Waiting | Stage::Reported(Reply::Running) => true,
            Stage::Reported(Reply::Acknowledged) => reply != Reply::Running,
            _ => false,
        }
    }

    /// Follow an observed write. A rewritten terminal answer can never
    /// reopen an authorization. Clearing a record closes it as well.
    pub fn observe(&mut self, key: &K, present: bool, current: bool, reply: Option<Reply>) {
        if key != &self.result {
            return;
        }
        self.owned = present && current;
        if !self.owned {
            self.close();
            return;
        }
        self.stage = match (self.stage, reply) {
            (stage, Some(answer)) if Self::permits(stage, answer) => Stage::Reported(answer),
            (Stage::Reported(old), Some(next)) if old == next => Stage::Reported(old),
            _ => Stage::Closed,
        };
    }

    /// Losing the authority never erases the identity of the reserved
    /// result. The host can still remove its own data at expiry.
    pub fn close(&mut self) {
        self.stage = Stage::Closed;
    }
}
