// SPDX-License-Identifier: MPL-2.0

//! A disposable snapshot owned by the lifetime of config's local stream.
//! No client query or caller identity goes to config. A disconnected owner
//! cannot leave a previous installation's objects behind.
use crate::api::store::{ArchiveDemand, ArchivePart};
use protocol::history::{Hash, History};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};
use tokio::sync::{mpsc, oneshot};
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Status, Streaming};

#[derive(Default)]
pub(super) struct Snapshot {
    pub history: History,
    pub aside: BTreeSet<Hash>,
}

type Job = oneshot::Sender<Arc<Snapshot>>;

#[derive(Default)]
pub(crate) struct Archive(Mutex<Option<mpsc::Sender<Job>>>);

impl Archive {
    pub(super) async fn read(&self) -> Option<Arc<Snapshot>> {
        let (tx, rx) = oneshot::channel();
        self.0.lock().ok()?.as_ref()?.try_send(tx).ok()?;
        tokio::time::timeout(std::time::Duration::from_secs(30), rx)
            .await
            .ok()?
            .ok()
    }

    pub(super) fn connect(
        &self,
        mut input: Streaming<ArchivePart>,
    ) -> ReceiverStream<Result<ArchiveDemand, Status>> {
        let (requests, mut jobs) = mpsc::channel::<Job>(1);
        *self.0.lock().expect("archive registration") = Some(requests);
        let (out, stream) = mpsc::channel(1);
        tokio::spawn(async move {
            let mut generation = None;
            let mut cached = Arc::new(Snapshot::default());
            loop {
                let reply = tokio::select! {
                    _ = out.closed() => return,
                    job = jobs.recv() => match job { Some(j) => j, None => return },
                };
                // An older reader can keep its immutable snapshot. A delta
                // requires exclusive ownership of the previous snapshot.
                let base = generation.filter(|_| Arc::strong_count(&cached) == 1);
                if out
                    .send(Ok(ArchiveDemand { generation: base }))
                    .await
                    .is_err()
                {
                    return;
                }
                let mut next = Snapshot::default();
                let mut bytes = 0;
                loop {
                    let Ok(Some(part)) = input.message().await else {
                        return;
                    };
                    if part.unavailable {
                        break;
                    }
                    if part.append {
                        if base.is_none() || generation.is_none() || bytes != 0 {
                            return;
                        }
                        let Ok(previous) = Arc::try_unwrap(std::mem::take(&mut cached)) else {
                            return;
                        };
                        next = previous;
                        // Any interruption now requires a full replacement.
                        generation = None;
                        continue;
                    }
                    if let Some(id) = part.complete {
                        if Some(id) != generation {
                            cached = Arc::new(next);
                            generation = Some(id);
                        }
                        let _ = reply.send(cached.clone());
                        break;
                    }
                    for object in &part.objects {
                        bytes += object.len();
                        if bytes > 128 << 20 {
                            return;
                        }
                    }
                    let Ok(updated) = tokio::task::spawn_blocking(move || {
                        for object in part.objects {
                            if let Some(hash) = object
                                .strip_prefix(b"aside ")
                                .and_then(|v| std::str::from_utf8(v).ok())
                                .and_then(Hash::parse)
                            {
                                next.aside.insert(hash);
                            } else {
                                next.history.insert(&object);
                            }
                        }
                        next
                    })
                    .await
                    else {
                        return;
                    };
                    next = updated;
                }
            }
        });
        ReceiverStream::new(stream)
    }
}
