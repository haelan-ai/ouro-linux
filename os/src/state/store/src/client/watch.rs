// SPDX-License-Identifier: MPL-2.0

//! The connection supplies ordered messages. Ouro decides when those
//! messages form a complete answer. Keep the distinction between a local
//! timer expiring and the server ending the stream with a deadline error.
#[cfg(test)]
mod tests;

use super::{
    Client, Collection, Condition, Event, Record, Runtime, Status, Streaming, block_within, failed,
    into_io, store_api,
};
use protocol::client::watch::{Delivery, Fault, Frame, Observe, Step, Stream};
use std::{io, time::Duration};
use store_api::watch_all_request::Opening;

impl Client {
    /// Turns this client into a watch on `records`. See
    /// [`Store::watch`](crate::Store::watch) for what it delivers.
    pub fn watch(self, collection: &Collection) -> io::Result<Watch> {
        let request = store_api::Collection::from(collection.clone());
        let mut store = self.store.clone();
        let events = self
            .call(async move { store.watch(request).await })
            .map_err(into_io)?;
        Ok(self.into_watch(events, Some(collection.clone())))
    }

    /// Turns this client into a watch on the whole store: a snapshot of
    /// every record, then every change. See
    /// [`Store::watch_all`](crate::Store::watch_all).
    pub fn watch_all(self) -> io::Result<Watch> {
        self.open_all(Opening::Follow)
    }

    /// One opening for drift comparisons. Older stores can return additional
    /// records, so always select marked values by their disclosed schemas.
    pub fn marked_snapshot(self) -> io::Result<Vec<Record>> {
        self.snapshot(Opening::Marked)
    }

    /// A final cut for history, including declarations of empty collections.
    /// The receiver still checks every declaration and retention policy.
    pub fn persisted_snapshot(self) -> io::Result<Vec<Record>> {
        self.snapshot(Opening::Persisted)
    }

    fn snapshot(self, opening: Opening) -> io::Result<Vec<Record>> {
        match self.open_all(opening)?.next_event()? {
            Event::Snapshot(rows) => Ok(rows),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "missing store snapshot",
            )),
        }
    }

    fn open_all(self, opening: Opening) -> io::Result<Watch> {
        let mut store = self.store.clone();
        let events = self
            .call(async move {
                store
                    .watch_all(store_api::WatchAllRequest {
                        opening: opening.into(),
                    })
                    .await
            })
            .map_err(into_io)?;
        Ok(self.into_watch(events, None))
    }

    fn into_watch(
        self,
        events: Streaming<store_api::Event>,
        collection: Option<Collection>,
    ) -> Watch {
        Watch {
            events,
            timeout: self.timeout,
            runtime: self.runtime,
            stream: Stream::new(collection),
        }
    }
}

/// Owns one subscription. Reconnection takes a new client and produces a
/// new opening. A reconnect cannot tell us which changes went unobserved.
pub struct Watch {
    events: Streaming<store_api::Event>,
    timeout: Option<Duration>,
    runtime: Runtime,
    stream: Stream<Record, Condition>,
}

impl Watch {
    /// The first event is a complete record snapshot. A local timeout
    /// leaves partial rows inside the receiver for a retry. A broken
    /// connection discards them and ends this watch.
    pub fn next_event(&mut self) -> io::Result<Event> {
        self.observe(()).map(|[event]| event)
    }

    /// Has this source delivered all the rows and initial conditions
    /// from the same opening? Older whole-store streams without a count
    /// cannot answer yes. Completeness alone says nothing about health.
    pub fn opening_complete(&self) -> bool {
        self.stream.opening_complete()
    }

    /// Number of initial conditions still expected, when the opening
    /// supplies a count. An unknown count cannot certify an empty set.
    pub fn pending_conditions(&self) -> Option<u32> {
        self.stream.pending_conditions()
    }

    /// Bound how long to wait for each incoming message.
    pub fn set_timeout(&mut self, timeout: Option<Duration>) {
        self.timeout = timeout;
    }
}

impl Observe for Watch {
    type Row = Record;
    type Condition = Condition;
    type Error = io::Error;
    type Batch = [Event; 1];
    const DELIVERY: Delivery = Delivery::Ordered;

    fn observe(&mut self, (): ()) -> io::Result<Self::Batch> {
        loop {
            if self.stream.is_closed() {
                return Err(fault(Fault::Closed));
            }
            let response = block_within(&self.runtime, self.timeout, self.events.message());
            match receive(&mut self.stream, response)? {
                Step::Buffered => continue,
                Step::Ready(event) => return Ok([event]),
                Step::TimedOut => {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "no answer in time"));
                }
            }
        }
    }
}

fn fault(error: Fault) -> io::Error {
    let kind = match error {
        Fault::Closed => io::ErrorKind::UnexpectedEof,
        _ => io::ErrorKind::InvalidData,
    };
    io::Error::new(kind, error)
}

// The outer result belongs to the local wait. An inner error is a
// terminal status sent by the peer, even when its name is TimedOut.
fn receive(
    stream: &mut Stream<Record, Condition>,
    response: io::Result<Result<Option<store_api::Event>, Status>>,
) -> io::Result<Step<Record, Condition>> {
    use store_api::event::Event::SnapshotPart;
    let message = match response {
        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
            return stream.receive(Frame::Timeout).map_err(fault);
        }
        Err(error) => {
            stream.close();
            return Err(error);
        }
        Ok(Err(status)) => {
            stream.close();
            return Err(failed(&status));
        }
        Ok(Ok(None)) => return stream.receive(Frame::End).map_err(fault),
        Ok(Ok(Some(message))) => message,
    };
    let count = message.initial_conditions;
    let input = match message.event {
        Some(SnapshotPart(part)) => Frame::Part {
            rows: part.records.into_iter().map(Into::into).collect(),
            last: part.last,
        },
        _ => match Event::try_from(message) {
            Ok(event) => Frame::Message(event),
            Err(status) => {
                stream.close();
                return Err(failed(&status));
            }
        },
    };
    stream.receive_with_count(input, count).map_err(fault)
}
