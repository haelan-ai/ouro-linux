// SPDX-License-Identifier: MPL-2.0

//! Search may read only the committed prefixes of the retained segments.
//! A writer publishes a handful of atomic words. It never waits for the
//! search service, allocates an index, or sends a message to a reader.
use super::{Client, File, PathBuf, Read, SEGMENTS, SOCKET, START, Seek, SeekFrom, segment};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering::SeqCst},
};
use store::api::store::ArchivePart;

#[derive(Default)]
struct Positions {
    generation: AtomicU64,
    slots: [(AtomicU64, AtomicU64); SEGMENTS as usize],
}

pub(super) struct Publication(Arc<Positions>);

impl Publication {
    pub(super) fn new(ordered: &[segment::Segment]) -> Self {
        let slots = Arc::<Positions>::default();
        for s in ordered {
            slots.slots[s.index].0.store(s.sequence, SeqCst);
            slots.slots[s.index].1.store(s.end as u64, SeqCst);
        }
        Self(slots)
    }

    pub(super) fn begin(&self) {
        self.0.generation.fetch_or(1, SeqCst);
    }

    pub(super) fn commit(&self, slot: u64, sequence: u64, end: u64) {
        let pair = &self.0.slots[slot as usize];
        pair.0.store(sequence, SeqCst);
        pair.1.store(end, SeqCst);
        self.0.generation.fetch_add(1, SeqCst);
    }

    pub(super) fn serve(&self, device: PathBuf, size: u64) {
        let weak = Arc::downgrade(&self.0);
        let _ = std::thread::Builder::new()
            .name("history-reader".into())
            .spawn(move || {
                while weak.strong_count() > 0 {
                    if let Ok(mut client) = Client::connect(SOCKET) {
                        let mut previous: Option<(u64, Vec<Prefix>)> = None;
                        let _ = client.serve_archive(
                            || weak.strong_count() > 0,
                            |cached, send| {
                                let positions = weak.upgrade()?;
                                let id = positions.generation.load(SeqCst);
                                if id & 1 != 0 {
                                    return None;
                                }
                                if Some(id) != cached {
                                    let mut file = File::open(&device).ok()?;
                                    let parts = positions.prefixes();
                                    let base = previous
                                        .as_ref()
                                        .filter(|(id, _)| Some(*id) == cached)
                                        .map(|(_, p)| p.as_slice())
                                        .unwrap_or_default();
                                    supply(&mut file, size, &parts, base, send)?;
                                    previous = Some((id, parts));
                                }
                                (weak.strong_count() > 1 && positions.generation.load(SeqCst) == id)
                                    .then_some(id)
                            },
                        );
                    }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
            });
    }
}

// Sequence, physical slot, committed end. A slot reused under a new
// sequence invalidates the old snapshot, even at the same final length.
type Prefix = (u64, u64, u64);
impl Positions {
    fn prefixes(&self) -> Vec<Prefix> {
        let mut parts: Vec<_> = self
            .slots
            .iter()
            .enumerate()
            .filter_map(|(i, (seq, end))| {
                let length = end.load(SeqCst);
                (length != 0).then(|| (seq.load(SeqCst), i as u64, length))
            })
            .collect();
        parts.sort_unstable();
        parts
    }
}

fn supply(
    file: &mut (impl Read + Seek),
    size: u64,
    parts: &[Prefix],
    base: &[Prefix],
    send: &mut dyn FnMut(ArchivePart) -> bool,
) -> Option<()> {
    let append = !base.is_empty()
        && base.len() == parts.len()
        && base
            .iter()
            .zip(parts)
            .all(|(&(seq, i, n), &(seq2, i2, m))| seq == seq2 && i == i2 && n <= m);
    if append
        && !send(ArchivePart {
            append: true,
            ..Default::default()
        })
    {
        return None;
    }
    let mut budget = 128_u64 << 20;
    for (slot, &(sequence, index, length)) in parts.iter().enumerate() {
        budget = budget.checked_sub(length)?;
        if length > size {
            return None;
        }
        let start = START + index * size;
        let head = segment::HEADER as u64;
        let begin = if append { base[slot].2 } else { head };
        if append && begin == length {
            continue;
        }
        if begin < head || begin > length {
            return None;
        }
        let mut bytes = vec![0; (head + length - begin) as usize];
        file.seek(SeekFrom::Start(start)).ok()?;
        file.read_exact(&mut bytes[..segment::HEADER]).ok()?;
        file.seek(SeekFrom::Start(start + begin)).ok()?;
        file.read_exact(&mut bytes[segment::HEADER..]).ok()?;
        let (seen, _, objects, end) = segment::read(&bytes)?;
        if seen != sequence || end != bytes.len() {
            return None;
        }
        drop(bytes);
        let mut part = ArchivePart::default();
        let mut count = 0;
        for object in objects {
            if object.len() > 32 << 20 {
                return None;
            }
            if count != 0 && count + object.len() > 1 << 20 {
                if !send(std::mem::take(&mut part)) {
                    return None;
                }
                count = 0;
            }
            count += object.len();
            part.objects.push(object);
        }
        if count != 0 && !send(part) {
            return None;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn search_reads_only_committed_frames_in_sequence_across_rotation() {
        let mut disk = vec![0; START as usize + 4 * 512];
        let publication = Publication::new(&[]);
        for sequence in 0..6 {
            let index = sequence % 4;
            let at = (START + index * 512) as usize;
            let mut bytes = segment::header(sequence, [0; 32]);
            bytes.extend(segment::frame(format!("blob\n{sequence}").as_bytes()));
            publication.begin();
            assert_eq!(publication.0.generation.load(SeqCst) % 2, 1);
            disk[at..at + bytes.len()].copy_from_slice(&bytes);
            publication.commit(index, sequence, bytes.len() as u64);
        }
        let mut result = Vec::new();
        let id = publication.0.generation.load(SeqCst);
        assert_eq!(id, 12);
        supply(
            &mut Cursor::new(&disk),
            512,
            &publication.0.prefixes(),
            &[],
            &mut |batch| {
                result.extend(batch.objects);
                true
            },
        )
        .unwrap();
        assert_eq!(
            result,
            (2..6)
                .map(|n| format!("blob\n{n}").into_bytes())
                .collect::<Vec<_>>()
        );
        let original = publication.0.prefixes();
        let mut more = original.clone();
        let tail = more.last_mut().unwrap();
        let at = (START + tail.1 * 512 + tail.2) as usize;
        let delta = segment::frame(b"blob\nnew");
        disk[at..at + delta.len()].copy_from_slice(&delta);
        tail.2 += delta.len() as u64;
        let mut parts = Vec::new();
        supply(
            &mut Cursor::new(&disk),
            512,
            &more,
            &original,
            &mut |batch| {
                parts.push(batch);
                true
            },
        )
        .unwrap();
        assert_eq!(parts.len(), 2);
        assert!(parts[0].append);
        assert_eq!(parts[1].objects, vec![b"blob\nnew".to_vec()]);
        disk[START as usize + segment::HEADER + segment::FRAME_HEADER] ^= 1;
        assert!(
            supply(
                &mut Cursor::new(&disk),
                512,
                &publication.0.prefixes(),
                &[],
                &mut |_| true
            )
            .is_none()
        );
    }
}
