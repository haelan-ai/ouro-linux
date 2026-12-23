// SPDX-License-Identifier: MPL-2.0

//! Reuse is an offer. No seat position advances on a refusal.

use super::{
    Result, Seat,
    inference_api::{Prefix, Tokens, Vocabulary, feed::What},
};
use std::io;

impl Prefix {
    /// Accept only an entire static opening. Ordinary tokens may spell a
    /// control's name, but they can neither open nor close a section.
    pub fn accepts(&self, ids: &[u32], control: impl Fn(u32) -> bool) -> bool {
        let markers = [
            self.bos,
            self.system,
            self.system_end,
            self.tools,
            self.tools_end,
            self.settings,
            self.settings_end,
            self.inst,
        ];
        if markers
            .iter()
            .enumerate()
            .any(|(i, &id)| !control(id) || markers[..i].contains(&id))
        {
            return false;
        }
        let section = |tail: &mut &[u32], begin: u32, end: u32| {
            let Some(body) = tail.strip_prefix(&[begin]) else {
                return false;
            };
            let Some(stop) = body.iter().position(|&id| control(id)) else {
                return false;
            };
            *tail = &body[stop + 1..];
            body[stop] == end
        };
        let Some(mut tail) = ids.strip_prefix(&[self.bos]) else {
            return false;
        };
        section(&mut tail, self.system, self.system_end)
            && (tail.first() != Some(&self.tools) || section(&mut tail, self.tools, self.tools_end))
            && section(&mut tail, self.settings, self.settings_end)
            && tail.is_empty()
    }
}

impl Vocabulary {
    /// Static tokens before the first user turn. Unknown templates,
    /// missing controls and peers without the capability give zero.
    pub fn prefix_len(&self, ids: &[u32]) -> usize {
        let Some(p) = &self.prefix else { return 0 };
        let Some(n) = ids.iter().position(|id| *id == p.inst) else {
            return 0;
        };
        if n >= self.context as usize || ids[..n].iter().any(|&id| id as usize >= self.pieces.len())
        {
            return 0;
        }
        if p.accepts(&ids[..n], |id| self.control.contains(&id)) {
            n
        } else {
            0
        }
    }
}

impl Seat {
    /// Maximum number of tokens between the service's cancellation checks.
    pub const BATCH: usize = 64;

    /// Before feeding, offer this opening for reuse. A hit establishes
    /// exactly its tokens in this seat. A miss leaves the seat empty.
    pub fn reuse(&mut self, ids: &[u32]) -> Result<bool> {
        if ids.is_empty() || self.vocabulary.prefix.is_none() {
            return Ok(false);
        }
        let answer = self.send(
            What::Prefix(Tokens {
                position: 0,
                ids: ids.to_vec(),
            }),
            0,
            false,
            0.0,
        )?;
        if answer.tokens.is_empty() {
            return Ok(false);
        }
        if answer.tokens != ids {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the seat acknowledged a different prefix",
            )
            .into());
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_advertised_static_opening_precedes_the_user_turn() {
        let mut v = Vocabulary {
            pieces: vec![vec![]; 16],
            control: (1..=9).collect(),
            context: 64,
            ..Default::default()
        };
        let prompt = [1, 2, 10, 3, 4, 11, 5, 6, 12, 7, 8, 13];
        assert_eq!(v.prefix_len(&prompt), 0);
        v.prefix = Some(Prefix {
            bos: 1,
            system: 2,
            system_end: 3,
            tools: 4,
            tools_end: 5,
            settings: 6,
            settings_end: 7,
            inst: 8,
        });
        assert_eq!(v.prefix_len(&prompt), 10);
        assert_eq!(v.prefix_len(&[1, 2, 10, 3, 6, 12, 7, 8, 13]), 7);
        for len in 0..=10 {
            assert_eq!(v.prefix_len(&prompt[..len]), 0);
        }
        // A nested control, a forged boundary and an invalid token.
        for bad in [9, 8, 7, 20] {
            let mut changed = prompt;
            changed[2] = bad;
            assert_eq!(v.prefix_len(&changed), 0);
        }
        assert!(
            !v.prefix
                .as_ref()
                .unwrap()
                .accepts(&prompt, |id| v.control.contains(&id))
        );
        v.control.retain(|&id| id != 7);
        assert_eq!(v.prefix_len(&prompt), 0);
    }
}
