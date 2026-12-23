// SPDX-License-Identifier: MPL-2.0

//! Replay the same independent frames in two engines. Neither engine's
//! winners become the other engine's inputs, even on a permitted near tie.

use super::{
    Coverage, Engine, PROMPTS, Report, Result, STEPS, Shape, Verdict, compare, parse, verdict,
};

pub const REQUIRED: usize = STEPS * PROMPTS.len();

impl Default for Report {
    fn default() -> Self {
        Self {
            verdict: Verdict::Agree,
            predictions: 0,
            ties: 0,
            max_layer: 0.,
            max_score: 0.,
        }
    }
}

impl Report {
    fn add(&mut self, other: Self) {
        self.verdict = verdict::combine(self.verdict, other.verdict);
        self.predictions += other.predictions;
        self.ties += other.ties;
        self.max_layer = self.max_layer.max(other.max_layer);
        self.max_score = self.max_score.max(other.max_score);
    }
}

#[derive(Debug, Default)]
pub struct Suite {
    pub cpu: Report,
    pub gpu: Report,
}

impl Suite {
    pub fn verdict(&self, same_model: bool) -> Verdict {
        verdict::paired(
            same_model,
            REQUIRED,
            self.cpu.predictions,
            self.gpu.predictions,
            self.cpu.verdict,
            self.gpu.verdict,
        )
    }
}

/// Each prompt starts a new recurrent state. The GPU resets its reserved
/// sequence at position zero. The CPU is discarded before opening the next.
pub fn run<C: Engine>(
    frames: [&[u8]; PROMPTS.len()],
    shape: Shape,
    encode: impl Fn(&str) -> Vec<u32>,
    mut cpu: impl FnMut() -> Result<C>,
    gpu: &mut impl Engine,
    mut progress: impl FnMut(&Suite, usize, &str) -> Result,
) -> Result<Suite> {
    let mut suite = Suite::default();
    for (i, (prompt, frame)) in PROMPTS.into_iter().zip(frames).enumerate() {
        let ids = encode(prompt);
        let trace = parse(frame, &ids, shape, STEPS)
            .map_err(|e| format!("reference prompt {}: {e}", i + 1))?;
        progress(&suite, i + 1, "cpu")?;
        suite.cpu.add(
            compare(&mut cpu()?, Coverage::LayersAndLogits, &ids, &trace, STEPS)
                .map_err(|e| format!("CPU prompt {}: {e}", i + 1))?,
        );
        progress(&suite, i + 1, "gpu")?;
        suite.gpu.add(
            compare(gpu, Coverage::Logits, &ids, &trace, STEPS)
                .map_err(|e| format!("GPU prompt {}: {e}", i + 1))?,
        );
    }
    Ok(suite)
}
