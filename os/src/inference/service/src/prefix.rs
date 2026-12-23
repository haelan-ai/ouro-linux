// SPDX-License-Identifier: MPL-2.0

//! Admission and lifetime of one Nano prefix. A loaded model owns a single
//! cache. The token and caller checks here precede the helper's independent
//! check of the actual saved sequence.

use store::{api::inference::Prefix, server::Asker};
use tokenizer::Tokenizer;

/// Read marker IDs from the loaded tokenizer. Disable the capability when
/// any marker is missing, ambiguous, or ordinary text.
pub fn framing(tokenizer: &Tokenizer) -> Option<Prefix> {
    if !tokenizer::effort::Effort::nano(tokenizer.template.as_deref()) {
        return None;
    }
    let id = |text: &str| match tokenizer.encode(text)[..] {
        [id] if tokenizer.is_control(id) => Some(id),
        _ => None,
    };
    let frame = Prefix {
        bos: id("<s>")?,
        system: id("[SYSTEM_PROMPT]")?,
        system_end: id("[/SYSTEM_PROMPT]")?,
        tools: id("[AVAILABLE_TOOLS]")?,
        tools_end: id("[/AVAILABLE_TOOLS]")?,
        settings: id("[MODEL_SETTINGS]")?,
        settings_end: id("[/MODEL_SETTINGS]")?,
        inst: id("[INST]")?,
    };
    frame
        .accepts(
            &[
                frame.bos,
                frame.system,
                frame.system_end,
                frame.settings,
                frame.settings_end,
            ],
            |id| tokenizer.is_control(id),
        )
        .then_some(frame)
}

/// Names sharing a file do not share a prefix. Asker includes the calling
/// identity and its declared permissions. An API grant is per call.
pub struct Opening {
    name: String,
    caller: Asker,
    tokens: Vec<u32>,
}

/// Guard both halves with the same model-local lock. A rejected capture
/// must leave no identity pointing at a different GPU checkpoint.
#[derive(Default)]
pub struct Cache(Option<Opening>);

impl Cache {
    /// An offer is separate from the feed. Only a confirmed restore may
    /// advance the seat. Otherwise the caller feeds from position zero.
    pub fn offer(
        &self,
        opening: Opening,
        fresh: bool,
        framed: bool,
        restore: impl FnOnce(&[u32]) -> Result<bool, String>,
    ) -> Result<Offer, String> {
        let previous = self.0.as_ref();
        let same_caller = previous
            .is_some_and(|saved| saved.name == opening.name && saved.caller == opening.caller);
        let same_tokens =
            same_caller && previous.is_some_and(|saved| saved.tokens == opening.tokens);
        if transformer::nemochonk::schedule::reuse(fresh, same_caller, framed, same_tokens)
            && restore(&opening.tokens)?
        {
            return Ok(Offer::Restored(opening.tokens));
        }
        if fresh && framed {
            Ok(Offer::Capture(opening))
        } else {
            Ok(Offer::Ignored)
        }
    }

    /// Publish the key only after the helper has saved that exact prefix.
    pub fn capture(
        &mut self,
        opening: Opening,
        save: impl FnOnce(&[u32]) -> Result<bool, String>,
    ) -> Result<(), String> {
        self.0 = None;
        if save(&opening.tokens)? {
            self.0 = Some(opening);
        }
        Ok(())
    }
}

pub enum Offer {
    Ignored,
    Restored(Vec<u32>),
    Capture(Opening),
}

impl Opening {
    pub fn new(name: &str, caller: &Asker, tokens: Vec<u32>) -> Self {
        Self {
            name: name.into(),
            caller: caller.clone(),
            tokens,
        }
    }

    /// A miss is eligible for capture only until the first rewind,
    /// divergent token or completed lead-in. When a batch crosses the
    /// boundary, process just the lead-in first, then the private suffix.
    pub fn boundary(&self, position: usize, held: usize, tokens: &[u32]) -> Option<usize> {
        if position != held {
            return None;
        }
        let remaining = self.tokens.get(position..)?;
        let n = remaining.len().min(tokens.len());
        (n != 0 && remaining[..n] == tokens[..n]).then_some(remaining.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn requester() -> Asker {
        Asker {
            requester: "user 7 on the node".into(),
            permissions: Some(vec!["x".into()]),
            grant: None,
        }
    }

    fn sample() -> Opening {
        Opening::new("primary", &requester(), vec![1, 2, 3])
    }

    #[test]
    fn prefix_requires_exact_identity_framing_and_successful_capture() {
        let mut cache = Cache::default();
        let unreachable = |_: &[u32]| panic!("an unmatched opening must not query the device");
        assert!(matches!(
            cache.offer(sample(), true, true, unreachable),
            Ok(Offer::Capture(_))
        ));
        cache.capture(sample(), |_| Ok(true)).unwrap();
        for changed in [
            Opening::new("alias", &requester(), vec![1, 2, 3]),
            Opening::new(
                "primary",
                &Asker {
                    requester: "another".into(),
                    ..requester()
                },
                vec![1, 2, 3],
            ),
            Opening::new(
                "primary",
                &Asker {
                    permissions: None,
                    ..requester()
                },
                vec![1, 2, 3],
            ),
            Opening::new(
                "primary",
                &Asker {
                    grant: Some("new".into()),
                    ..requester()
                },
                vec![1, 2, 3],
            ),
            Opening::new("primary", &requester(), vec![1, 2]),
            Opening::new("primary", &requester(), vec![1, 3, 2]),
        ] {
            assert!(matches!(
                cache.offer(changed, true, true, unreachable),
                Ok(Offer::Capture(_))
            ));
        }
        for (fresh, framed) in [(false, true), (true, false)] {
            assert!(matches!(
                cache.offer(sample(), fresh, framed, unreachable),
                Ok(Offer::Ignored)
            ));
        }
        assert!(matches!(
            cache.offer(sample(), true, true, |_| Ok(false)),
            Ok(Offer::Capture(_))
        ));
        assert!(
            matches!(cache.offer(sample(), true, true, |_| Ok(true)), Ok(Offer::Restored(ids)) if ids == [1, 2, 3])
        );
        cache.capture(sample(), |_| Ok(false)).unwrap();
        assert!(matches!(
            cache.offer(sample(), true, true, unreachable),
            Ok(Offer::Capture(_))
        ));
        cache.capture(sample(), |_| Ok(true)).unwrap();
        assert!(
            cache
                .capture(sample(), |_| Err("save failed".into()))
                .is_err()
        );
        assert!(matches!(
            cache.offer(sample(), true, true, unreachable),
            Ok(Offer::Capture(_))
        ));
    }

    #[test]
    fn prefix_ends_before_the_private_tokens_even_inside_a_batch() {
        let opening = sample();
        assert_eq!(opening.boundary(0, 0, &[1]), Some(3));
        assert_eq!(opening.boundary(1, 1, &[2, 3, 4, 5]), Some(2));
        assert_eq!(opening.boundary(1, 1, &[2, 7]), None);
        assert_eq!(opening.boundary(0, 1, &[1]), None);
        assert_eq!(opening.boundary(3, 3, &[4]), None);
    }
}
