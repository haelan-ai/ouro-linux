// SPDX-License-Identifier: MPL-2.0

//! A context is the number of positions in one conversation. The model
//! bounds the positions it understands. The attention kernel can impose
//! a tighter bound. Finally every conversation needs its own cache, even
//! when the model weights are shared.

use crate::{Config, hybrid};

/// Save the first completed feed crossing each doubling of the prefix
/// length, starting at a full batch. One seat therefore needs at most one
/// entry per bit of its context length. A feed can straddle a boundary.
pub(crate) fn checkpoint(start: usize, end: usize, batch: usize) -> bool {
    end >= batch && start.leading_zeros() > end.leading_zeros()
}

/// Bytes reserved for each conversation, independent of model weights.
/// The pooled index rounds up to whole blocks, even for the last token.
pub struct Cache {
    model: usize,
    fixed: usize,
    position: usize,
    block: usize,
    pooled: usize,
}

impl Cache {
    /// Read the dimensions before allocating the CPU model's caches.
    /// The hybrid layout also depends on the mix of recurrent layers.
    pub fn cpu(header: &gguf::Header, file: &[u8]) -> Result<Self, crate::Error> {
        if crate::nemochonk::is(header) {
            Ok(Self::nemochonk(&crate::nemochonk::Layout::read(
                header,
                file.len(),
            )?))
        } else if hybrid::is(header) {
            let weights = hybrid::Weights::read(header, file.len(), usize::MAX, &mut |range| {
                Ok(file[range].to_vec())
            })?;
            Ok(Self::hybrid(&weights, 0))
        } else {
            Ok(Self::dense(&Config::new(header)?))
        }
    }

    /// Three previous convolution inputs and one rectangular state per
    /// recurrent layer. Attention stores one key, value and index per
    /// position. Include the replay tokens, last logits and selection scratch.
    pub fn nemochonk(c: &crate::nemochonk::Layout) -> Self {
        let recurrent = c.blocks.iter().filter(|b| b.recurrent).count();
        let full = c.blocks.len() - recurrent;
        let mixed = 4 * c.groups * c.state + 3 * c.inner;
        let carried = recurrent.saturating_mul(3 * mixed + c.state * c.inner);
        let kv = full.saturating_mul(c.head.saturating_mul(2).saturating_add(c.index_width));
        Self {
            model: c.context,
            fixed: carried.saturating_add(c.vocabulary).saturating_mul(4),
            position: kv
                .saturating_add(3)
                .saturating_mul(4)
                .saturating_add(size_of::<usize>()),
            block: 1,
            pooled: 0,
        }
    }

    pub fn bytes(&self, tokens: usize) -> Option<usize> {
        self.position
            .checked_mul(tokens)?
            .checked_add(self.fixed)?
            .checked_add(self.pooled.checked_mul(tokens.div_ceil(self.block))?)
    }

    pub fn dense(c: &Config) -> Self {
        // Two half-precision vectors per layer. Allow one float score
        // per query head so parallel attention can read the whole window.
        let kv = c.layers.saturating_mul(c.kv_heads).saturating_mul(c.head);
        Self {
            model: c.context,
            fixed: 0,
            position: kv.saturating_add(c.heads).saturating_mul(4),
            block: 1,
            pooled: 0,
        }
    }

    pub fn hybrid(weights: &hybrid::Weights, checkpoints: usize) -> Self {
        let c = &weights.config;
        let s = &weights.sizes;
        let p = &weights.ple;
        let full = weights
            .layers
            .iter()
            .filter(|l| matches!(l.mixer, hybrid::Mixer::Full(_)))
            .count();
        let linear = weights.layers.len() - full;
        // Recurrent layers carry the convolution and a state matrix.
        // Checkpoints duplicate that state and the embedding history.
        let qkv = s
            .k_heads
            .saturating_mul(2)
            .saturating_add(s.v_heads)
            .saturating_mul(s.state);
        let convolution = s.kernel.saturating_sub(1).saturating_mul(qkv);
        let heads = s.v_heads.saturating_mul(s.state).saturating_mul(s.state);
        let history = p
            .kernel
            .saturating_sub(1)
            .saturating_mul(p.ngram)
            .saturating_mul(s.streams)
            .saturating_mul(c.embedding);
        let carried = linear
            .saturating_mul(convolution.saturating_add(heads))
            .saturating_add(history)
            .saturating_mul(checkpoints.saturating_add(1));
        // A key/value pair takes four bytes per component. Full attention
        // also keeps raw index keys and a pooled key per block. Include
        // the score and block scratch space in each seat's estimate.
        let kv = c.kv_heads.saturating_mul(c.head);
        let position = full
            .saturating_mul(kv.saturating_add(s.index_width))
            .saturating_add(c.heads);
        Self {
            model: c.context,
            fixed: carried.saturating_mul(4),
            position: position.saturating_mul(4),
            block: s.block,
            pooled: full
                .saturating_mul(s.index_width)
                .saturating_add(2)
                .saturating_mul(4),
        }
    }

    /// Select once, before allocating any sequence. The budget is a
    /// snapshot after loading weights. Allocation still has to succeed.
    /// Omission chooses the largest fitting window. An explicit request
    /// either fits exactly or leaves a diagnostic with all three bounds.
    pub fn select(
        &self,
        requested: Option<u32>,
        kernel: usize,
        bytes: usize,
        seats: usize,
    ) -> Result<usize, String> {
        if self.block == 0 || self.position == 0 || seats == 0 {
            return Err("invalid cache dimensions for context allocation".into());
        }
        let budget = bytes / seats;
        let mut low = 0usize;
        let mut high = self.model.min(kernel).min(u32::MAX as usize);
        while low < high {
            let n = low + (high - low).div_ceil(2);
            let fits = self.bytes(n).is_some_and(|size| size <= budget);
            if fits {
                low = n;
            } else {
                high = n - 1;
            }
        }
        let selected = requested.map_or(low, |r| r as usize);
        if selected == 0 || selected > low {
            let request = requested.map_or_else(|| "automatic".to_owned(), |n| n.to_string());
            return Err(format!(
                "context {request} cannot load. At most {low} tokens fit per conversation (model {}, backend {kernel}, cache budget {bytes} bytes across {seats} conversations)",
                self.model
            ));
        }
        Ok(selected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_kernel_and_each_seats_bytes_all_bound_the_window() {
        let cache = Cache {
            model: 65536,
            fixed: 32,
            position: 4,
            block: 4,
            pooled: 8,
        };
        assert_eq!(cache.select(None, 100000, usize::MAX, 1), Ok(65536));
        assert_eq!(cache.select(None, 24576, usize::MAX, 2), Ok(24576));
        assert_eq!(cache.select(Some(20000), 24576, usize::MAX, 2), Ok(20000));
        assert!(cache.select(Some(24577), 24576, usize::MAX, 2).is_err());
        assert!(cache.select(Some(65537), 100000, usize::MAX, 1).is_err());
        // One more position needs a second pooled block in both seats.
        assert_eq!(cache.select(None, 100, 2 * (32 + 20 + 16) - 1, 2), Ok(4));
        assert_eq!(cache.select(Some(5), 100, 136, 2), Ok(5));
        assert!(cache.select(Some(5), 100, 135, 2).is_err());
        assert!(cache.select(None, 100, 32, 1).is_err());
        assert!(cache.select(Some(0), 100, 136, 1).is_err());
        assert!(cache.select(None, 0, 136, 1).is_err());
        assert!(cache.select(None, 100, 136, 0).is_err());
        let large = Cache {
            position: usize::MAX,
            ..cache
        };
        assert!(large.select(None, usize::MAX, usize::MAX, 1).is_err());
    }
}
