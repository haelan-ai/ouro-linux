// SPDX-License-Identifier: MPL-2.0

//! An admitted change and the story of that change can reach different
//! people at different times. A gardener may already have opened a vent
//! when the greenhouse log runs out of space. The repair is to deliver
//! the missing entry. Opening the vent again would be another operation.
//!
//! [Publications] reserves one place before the host decides. A failed
//! delivery keeps that place occupied. Readers may advance in sequence
//! without passing an earlier unpublished decision. This is an in-memory
//! ordering guarantee. The host is responsible for durable storage.

/// One ordered stream. E is the evidence for the reader. D is a private
/// continuation that may leave this stream only after publication.
pub struct Publications<E, D = ()> {
    last: u64,
    waiting: Option<(E, D)>,
}

impl<E, D> Default for Publications<E, D> {
    fn default() -> Self {
        Self {
            last: 0,
            waiting: None,
        }
    }
}

/// Why a fresh decision cannot start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocked {
    /// An earlier entry has to reach the reader first.
    Pending,
    /// Reusing a sequence number could hide a new change.
    Exhausted,
}

/// The exclusive right to occupy this position. Dropping a refused
/// turn leaves a gap. No other turn can publish using its number.
///
/// ```compile_fail,E0382
/// # use ouro::engine::publication::Publications;
/// let mut stream = Publications::default();
/// let turn = stream.begin().unwrap();
/// turn.record("open", ());
/// turn.record("close", ());
/// ```
#[must_use]
pub struct Turn<'a, E, D> {
    stream: &'a mut Publications<E, D>,
}

impl<E, D> Publications<E, D> {
    /// Reserve before performing the operation. A pending entry blocks
    /// later writers even when the reader fails more than once.
    pub fn begin(&mut self) -> Result<Turn<'_, E, D>, Blocked> {
        if self.waiting.is_some() {
            return Err(Blocked::Pending);
        }
        self.last = self.last.checked_add(1).ok_or(Blocked::Exhausted)?;
        Ok(Turn { stream: self })
    }

    /// Retry delivery of the original evidence. A writer can borrow the
    /// entry, never the continuation. The host must acknowledge only a
    /// successful publication and use the sequence number for idempotence.
    pub fn publish<F>(
        &mut self,
        write: impl FnOnce(u64, &E) -> Result<(), F>,
    ) -> Result<Option<(u64, D)>, F> {
        let Some((evidence, _)) = &self.waiting else {
            return Ok(None);
        };
        write(self.last, evidence)?;
        Ok(self.waiting.take().map(|(_, due)| (self.last, due)))
    }
}

impl<'a, E, D> Turn<'a, E, D> {
    /// The same number identifies the operation and its history entry.
    pub fn number(&self) -> u64 {
        self.stream.last
    }

    /// Seal the evidence and any deferred work before attempting delivery.
    pub fn record(self, evidence: E, due: D) -> &'a mut Publications<E, D> {
        self.stream.waiting = Some((evidence, due));
        self.stream
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reader_can_fail_without_receiving_the_operation_again() {
        let mut stream = Publications::default();
        let turn = stream.begin().unwrap();
        let number = turn.number();
        turn.record(String::from("vent opened"), "notify");
        for _ in 0..2 {
            assert_eq!(
                stream.publish(|n, text| {
                    assert_eq!(n, number);
                    assert_eq!(text, "vent opened");
                    Err("full")
                }),
                Err("full")
            );
            assert!(matches!(stream.begin(), Err(Blocked::Pending)));
        }
        assert_eq!(
            stream.publish(|_, _| Ok::<_, ()>(())),
            Ok(Some((number, "notify")))
        );
        assert_eq!(
            stream.publish::<()>(|_, _| panic!("duplicate write")),
            Ok(None)
        );
        assert_eq!(stream.begin().unwrap().number(), number + 1);
    }

    #[test]
    fn refusing_a_turn_leaves_its_number_spent() {
        let mut stream: Publications<()> = Publications {
            last: u64::MAX - 1,
            waiting: None,
        };
        assert_eq!(stream.begin().unwrap().number(), u64::MAX);
        assert!(matches!(stream.begin(), Err(Blocked::Exhausted)));
    }
}
