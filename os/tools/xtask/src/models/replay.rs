// SPDX-License-Identifier: MPL-2.0

//! Compare scores over an authenticated inference seat. Only the fixed
//! prompt IDs and the next reference IDs go to the node. The client
//! retains the local trace, including every expected score and residual.

use std::{env, fs::File, io::Read, path::Path};

use store::{
    api::inference::{Next, Tokens, Vocabulary, feed::What},
    client::Seat,
};
use transformer::{
    fidelity::{
        self, Coverage, Engine, PROMPTS, Result, STEPS, Shape, Verdict, bundle, suite, verdict,
    },
    nemochonk::Layout,
};

use super::{NANO, NANO_HEADER, NANO_HEADER_HASH, NANO_LENGTH};

mod benchmark;

fn header(path: &Path) -> Result<(Shape, tokenizer::Tokenizer)> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(NANO_HEADER)
        .read_to_end(&mut bytes)?;
    if bytes.len() != NANO_HEADER as usize
        || release::hex(&attest::sha256(&bytes)) != NANO_HEADER_HASH
    {
        return Err("expected the pinned Nano header or full GGUF".into());
    }
    let header = gguf::read(bytes.as_slice())?;
    let t = tokenizer::Tokenizer::new(&header)?;
    let layout = Layout::read(&header, NANO_LENGTH as usize)?;
    Ok((Shape::nano(&layout, t.len())?, t))
}

fn read_trace(path: &Path, digest: &str) -> Result<Vec<u8>> {
    let file = File::open(path)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() > bundle::LIMIT as u64 {
        return Err("expected a local OQV1 file of at most 512 MiB".into());
    }
    let mut bytes = Vec::new();
    file.take(bundle::LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > bundle::LIMIT || release::hex(&attest::sha256(&bytes)) != digest {
        return Err("wrong size or SHA-256 for local trace".into());
    }
    Ok(bytes)
}

fn identity(v: &Vocabulary, shape: Shape, begin: Option<u32>) -> Result {
    if v.sha256 != NANO.1
        || v.placement != "gpu"
        || v.pieces.len() != shape.vocabulary
        || v.begin != begin
    {
        return Err("the seat does not hold the pinned Nano GPU model and vocabulary".into());
    }
    Ok(())
}

fn scores(next: Next, sent: &[u32], width: usize) -> Result<Vec<f32>> {
    if next.tokens != sent || next.logits.len() != width || !next.waiting.is_empty() {
        return Err("unexpected token acknowledgement or incomplete GPU scores".into());
    }
    Ok(next.logits)
}

struct Remote(Seat);

impl Remote {
    fn feed(&mut self, position: usize, ids: &[u32]) -> Result<Vec<f32>> {
        let tokens = Tokens {
            position: position.try_into()?,
            ids: ids.to_vec(),
        };
        let next = self.0.send(What::Tokens(tokens), 1, true, 0.)?;
        scores(next, ids, self.0.vocabulary.pieces.len())
    }
}

impl Engine for Remote {
    fn prompt(&mut self, ids: &[u32], _: &mut dyn FnMut(usize, &[f32])) -> Result<Vec<f32>> {
        self.feed(0, ids)
    }

    fn step(
        &mut self,
        token: u32,
        position: usize,
        _: &mut dyn FnMut(usize, &[f32]),
    ) -> Result<Vec<f32>> {
        self.feed(position, &[token])
    }
}

fn inputs(t: &tokenizer::Tokenizer, prompt: &str) -> Vec<u32> {
    let mut ids = Vec::new();
    if t.add_bos {
        ids.push(t.bos);
    }
    ids.extend(t.encode_plain(prompt));
    ids
}

pub(super) fn verify(name: &str, path: &Path) -> Result {
    if name != "mistral-5-nano-preview" {
        return Err("local trace replay requires mistral-5-nano-preview".into());
    }
    let node = env::var("VERIFY_NODE").map_err(|_| "set VERIFY_NODE=organization/node")?;
    let digest = env::var("TRACE_SHA256").map_err(|_| "set TRACE_SHA256 from the exporter")?;
    let gguf = env::var_os("NANO_GGUF").ok_or("set NANO_GGUF to the pinned Nano header or file")?;
    let (mut shape, t) = header(Path::new(&gguf))?;
    let bytes = read_trace(path, &digest)?;
    let frames = bundle::decode(&bytes, &[NANO.1])?;
    let mut corpus = Vec::new();
    // Reject any malformed frame before occupying a conversation.
    for (prompt, frame) in PROMPTS.into_iter().zip(frames) {
        let ids = inputs(&t, prompt);
        let predictions = fidelity::parse(frame, &ids, shape, STEPS)?;
        corpus.extend(ids);
        corpus.extend(predictions.into_iter().map(|p| p.next));
    }
    let benchmark = benchmark::Plan::requested(&corpus)?;
    let diagnostic = match env::var_os("BENCHMARK_DIAGNOSTIC") {
        None => false,
        Some(flag)
            if flag == "1" && benchmark.is_some() && env::var_os("BENCHMARK_BASE").is_some() =>
        {
            eprintln!("Diagnostic only. Cannot qualify the engine or report a speedup.");
            true
        }
        _ => return Err("BENCHMARK_DIAGNOSTIC=1 needs BENCHMARK_BASE and BENCHMARK_OUT".into()),
    };
    eprintln!(
        "Local trace sha256:{digest}, pinned model sha256:{}",
        NANO.1
    );
    let endpoint = host::nodes::resolve(Some(&node), None)?;
    if endpoint.filed_node().is_none() {
        return Err("verification needs a filed node".into());
    }
    let mut gpu = Remote(
        endpoint
            .connect(None)?
            .seat(name, |_| eprintln!("Waiting for a free conversation"))?,
    );
    let v = &gpu.0.vocabulary;
    identity(v, shape, t.add_bos.then_some(t.bos))?;
    shape.context = shape.context.min(v.context as usize);
    if let Some(plan) = &benchmark {
        plan.check(shape)?;
    }
    let mut result = Verdict::Agree;
    let mut count = 0;
    let mut worst = 0f64;
    let mut ties = 0;
    let mut matches = 0;
    for (i, (prompt, frame)) in PROMPTS.into_iter().zip(frames).enumerate() {
        let ids = inputs(&t, prompt);
        if gpu.0.encode(&[(prompt, true)])? != t.encode_plain(prompt) {
            return Err("the seat tokenizer differs from the pinned header".into());
        }
        let trace = fidelity::parse(frame, &ids, shape, STEPS)?;
        if diagnostic {
            for (step, expected) in trace.iter().enumerate() {
                let logits = if step == 0 {
                    gpu.feed(0, &ids)?
                } else {
                    gpu.feed(ids.len() + step - 1, &[trace[step - 1].next])?
                };
                let (same, error) = fidelity::observe_logits(&logits, &expected.logits)?;
                matches += usize::from(same);
                count += 1;
                worst = worst.max(error);
            }
            eprintln!(
                "Diagnostic so far: {matches}/{count} winners, maximum relative logit error {worst}"
            );
            continue;
        }
        let report = fidelity::compare(&mut gpu, Coverage::Logits, &ids, &trace, STEPS)
            .map_err(|e| format!("GPU prompt {}: {e}", i + 1))?;
        eprintln!(
            "GPU prompt {}/{}: {} predictions, {} ties, maximum relative logit error {}",
            i + 1,
            PROMPTS.len(),
            report.predictions,
            report.ties,
            report.max_score
        );
        count += report.predictions;
        ties += report.ties;
        worst = worst.max(report.max_score);
        result = verdict::combine(result, report.verdict);
    }
    if diagnostic {
        if count != suite::REQUIRED {
            return Err("incomplete diagnostic coverage".into());
        }
        if let Some(plan) = benchmark {
            plan.run(&mut gpu.0, &digest, false)?;
        }
        return Err("diagnostic only, no fidelity qualification".into());
    }
    let verdict = exact(count, result, ties, worst)?;
    println!(
        "{name} CUDA logits: {verdict:?} across {count} predictions, {ties} ties, maximum relative error {worst}"
    );
    if let Some(plan) = benchmark {
        plan.run(&mut gpu.0, &digest, true)?;
    }
    Ok(())
}

// The pinned Nano reference already matched at every prediction. A
// bounded difference or a near-tie would regress that qualification.
fn exact(
    count: usize,
    result: Verdict,
    ties: usize,
    worst: f64,
) -> std::result::Result<Verdict, String> {
    let completed = verdict::finish(suite::REQUIRED, count, result);
    let verdict = verdict::exact(completed, worst == 0., ties);
    if verdict != Verdict::Agree {
        return Err(format!(
            "Nano requires exact GPU agreement across {} predictions, observed {count} with {ties} ties and maximum relative error {worst}",
            suite::REQUIRED
        ));
    }
    Ok(verdict)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_requires_every_prediction_without_drift_or_ties() {
        let n = suite::REQUIRED;
        assert!(exact(n, Verdict::Agree, 0, 0.).is_ok());
        assert!(exact(n - 1, Verdict::Agree, 0, 0.).is_err());
        assert!(exact(n, Verdict::Agree, 0, f64::EPSILON).is_err());
        assert!(exact(n, Verdict::Agree, 0, f64::NAN).is_err());
        assert!(exact(n, Verdict::NearTie, 1, 0.).is_err());
        assert!(exact(n, Verdict::Reject, 0, 0.).is_err());
    }

    #[test]
    fn replay_checks_the_held_identity_and_acknowledged_input() {
        let shape = Shape {
            vocabulary: 2,
            width: 3,
            layers: 1,
            context: 64,
        };
        let mut v = Vocabulary {
            sha256: NANO.1.into(),
            placement: "gpu".into(),
            pieces: vec![vec![], vec![]],
            ..Default::default()
        };
        assert!(identity(&v, shape, None).is_ok());
        assert!(identity(&v, shape, Some(1)).is_err());
        v.placement = "cpu".into();
        assert!(identity(&v, shape, None).is_err());
        v.placement = "gpu".into();
        v.sha256.clear();
        assert!(identity(&v, shape, None).is_err());
        let next = Next {
            tokens: vec![1, 0],
            logits: vec![0., 1.],
            ..Default::default()
        };
        assert!(scores(next.clone(), &[0, 1], 2).is_err());
        assert!(scores(next.clone(), &[1, 0], 3).is_err());
        assert_eq!(scores(next, &[1, 0], 2).unwrap(), [0., 1.]);
    }

    #[test]
    fn replay_checks_supplied_reference_before_connecting() -> Result {
        let Some(trace) = env::var_os("TRACE_IN") else {
            return Ok(());
        };
        let gguf = env::var_os("NANO_GGUF").ok_or("missing header")?;
        let (shape, t) = header(Path::new(&gguf))?;
        let bytes = read_trace(Path::new(&trace), &env::var("TRACE_SHA256")?)?;
        for (prompt, frame) in PROMPTS.into_iter().zip(bundle::decode(&bytes, &[NANO.1])?) {
            let predictions = fidelity::parse(frame, &inputs(&t, prompt), shape, STEPS)?;
            assert_eq!(predictions.len(), STEPS);
        }
        Ok(())
    }
}
