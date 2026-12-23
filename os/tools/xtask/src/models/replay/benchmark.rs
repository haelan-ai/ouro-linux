// SPDX-License-Identifier: MPL-2.0

//! Fixed work over a single authenticated seat. The runner never feeds back
//! a measured winner. The transcript contains every input needed for replay.

use std::{
    env,
    fmt::Write as _,
    fs::File,
    io::{Read as _, Write as _},
    path::PathBuf,
    time::{Duration, Instant},
};

use super::{NANO, Next, Result, STEPS, Seat, Shape};

const RUNS: usize = 3;
const PHASES: [&str; 3] = ["prompt", "decode", "rewind"];

enum Output {
    Timings(PathBuf),
    Scores(PathBuf),
}

pub(super) struct Plan {
    output: Output,
    prompt: Vec<u32>,
    decode: Vec<u32>,
    keep: usize,
    suffix: Vec<u32>,
    reset: u32,
}

struct Sample {
    elapsed: [Duration; 3],
    winners: Vec<u32>,
}

impl Plan {
    pub(super) fn requested(corpus: &[u32]) -> Result<Option<Self>> {
        let profile = env::var_os("BENCHMARK_PROFILE");
        let timed = env::var_os("BENCHMARK_OUT");
        let scores = env::var_os("BENCHMARK_SCORES");
        let output = match (timed, scores) {
            (Some(path), None) => Output::Timings(path.into()),
            (None, Some(path)) => Output::Scores(path.into()),
            (None, None) if profile.is_none() && env::var_os("BENCHMARK_BASE").is_none() => {
                return Ok(None);
            }
            _ => return Err("choose exactly one of BENCHMARK_OUT and BENCHMARK_SCORES".into()),
        };
        let (Output::Timings(path) | Output::Scores(path)) = &output;
        if path.file_name().is_none() || path.try_exists()? {
            return Err("benchmark output must name a new file".into());
        }
        let (prompt, keep, end) = match profile.as_deref().map(|s| s.to_str()) {
            None | Some(Some("short")) => (512, 128, 512),
            Some(Some("investigation")) => (4705, 3405, 19443),
            _ => return Err("choose BENCHMARK_PROFILE=short or investigation".into()),
        };
        Ok(Some(Self::new(output, corpus, prompt, keep, end)?))
    }

    fn new(output: Output, corpus: &[u32], start: usize, keep: usize, end: usize) -> Result<Self> {
        if corpus.is_empty() || keep >= start || keep >= end {
            return Err("need a prompt and a proper shared prefix".into());
        }
        let mut source = corpus.iter().copied().cycle();
        let prompt: Vec<_> = source.by_ref().take(start).collect();
        let decode = source.take(STEPS).collect();
        // Break any common prefix with the last run before starting the clock.
        let reset = *corpus
            .iter()
            .find(|&&t| t != prompt[0])
            .ok_or("constant corpus")?;
        let suffix = corpus
            .iter()
            .copied()
            .cycle()
            .skip_while(|&id| id == prompt[keep])
            .take(end - keep)
            .collect();
        Ok(Self {
            output,
            prompt,
            decode,
            keep,
            suffix,
            reset,
        })
    }

    pub(super) fn check(&self, shape: Shape) -> Result {
        if self.prompt.len() + self.decode.len() > shape.context
            || self.keep + self.suffix.len() > shape.context
            || self
                .prompt
                .iter()
                .chain(&self.decode)
                .chain(&self.suffix)
                .chain([&self.reset])
                .any(|&id| id as usize >= shape.vocabulary)
        {
            return Err("benchmark exceeds the held context or vocabulary".into());
        }
        Ok(())
    }

    fn inputs(&self, digest: &str, context: u32) -> String {
        let mut text = format!(
            "seat-v1\t{}\t{digest}\t{context}\t{}\t{RUNS}\n",
            NANO.1,
            Seat::BATCH
        );
        for (phase, position, ids) in [
            ("reset", 0, std::slice::from_ref(&self.reset)),
            ("prompt", 0, self.prompt.as_slice()),
            ("decode", self.prompt.len(), &self.decode),
            ("rewind", self.keep, &self.suffix),
        ] {
            writeln!(text, "{phase}\t{position}\t{ids:?}").unwrap();
        }
        text
    }

    fn sample(&self, mut feed: impl FnMut(usize, &[u32]) -> Result<u32>) -> Result<Sample> {
        feed(0, &[self.reset])?;
        let mut winners = Vec::with_capacity(STEPS + 2);
        let start = Instant::now();
        winners.push(feed(0, &self.prompt)?);
        let prompt = start.elapsed();
        let start = Instant::now();
        for (i, id) in self.decode.iter().enumerate() {
            winners.push(feed(self.prompt.len() + i, std::slice::from_ref(id))?);
        }
        let decode = start.elapsed();
        let start = Instant::now();
        winners.push(feed(self.keep, &self.suffix)?);
        let rewind = start.elapsed();
        Ok(Sample {
            elapsed: [prompt, decode, rewind],
            winners,
        })
    }

    /// Check every logit on the same inputs as the latency test. Fetching
    /// full vectors and replaying the final prefix cold are never timed.
    fn score_report(
        &self,
        key: &str,
        width: usize,
        mut feed: impl FnMut(usize, &[u32]) -> Result<Vec<f32>>,
    ) -> Result<String> {
        let mut text = format!("scores-v1\t{key}\t{width}\n");
        let mut read = |position, ids: &[u32]| -> Result<_> {
            let row = feed(position, ids)?;
            if row.len() != width || width == 0 || row.iter().any(|v| !v.is_finite()) {
                return Err("incomplete or nonfinite benchmark logits".into());
            }
            let bytes: Vec<u8> = row.into_iter().flat_map(f32::to_le_bytes).collect();
            Ok(bytes)
        };
        let mut last = Vec::new();
        let mut step = 0;
        self.sample(|position, ids| {
            last = read(position, ids)?;
            writeln!(text, "{step}\t{}", release::hex(&attest::sha256(&last)))?;
            step += 1;
            Ok(0)
        })?;
        read(0, &[self.reset])?;
        let fresh = [&self.prompt[..self.keep], &self.suffix].concat();
        if read(0, &fresh)? != last {
            return Err("rewind logits differ from a fresh prompt".into());
        }
        Ok(text)
    }

    pub(super) fn run(&self, seat: &mut Seat, digest: &str, qualified: bool) -> Result {
        let width = seat.vocabulary.pieces.len();
        let mut text = self.inputs(digest, seat.vocabulary.context);
        let key = release::hex(&attest::sha256(text.as_bytes()));
        println!("Benchmark inputs sha256:{key}");
        let output = match &self.output {
            Output::Timings(path) => path,
            Output::Scores(path) => {
                if !qualified {
                    return Err("full score comparison requires exact reference agreement".into());
                }
                let report = self.score_report(&key, width, |position, ids| {
                    let tokens = super::Tokens {
                        position: position.try_into()?,
                        ids: ids.to_vec(),
                    };
                    let next = seat.send(super::What::Tokens(tokens), 1, true, 0.)?;
                    super::scores(next, ids, width)
                })?;
                println!("Rewind matches the fresh prompt bit for bit");
                if let Some(base) = env::var_os("BENCHMARK_BASE") {
                    let mut expected = Vec::new();
                    let file = File::open(base)?;
                    if !file.metadata()?.is_file() {
                        return Err("expected a regular score report".into());
                    }
                    file.take(report.len() as u64 + 1)
                        .read_to_end(&mut expected)?;
                    if expected != report.as_bytes() {
                        return Err("benchmark inputs or full logit vectors differ".into());
                    }
                    println!("All {} full logit vectors match the baseline", STEPS + 3);
                }
                File::create_new(path)?.write_all(report.as_bytes())?;
                return Ok(());
            }
        };
        writeln!(text, "sha256\t{key}").unwrap();
        writeln!(text, "run\tprompt_ns\tdecode_ns\trewind_ns\twinners").unwrap();
        let base = env::var_os("BENCHMARK_BASE")
            .map(|path| -> Result<_> {
                let mut previous = String::new();
                let file = File::open(path)?;
                if !file.metadata()?.is_file() || file.metadata()?.len() > 1 << 20 {
                    return Err("expected a benchmark file of at most 1 MiB".into());
                }
                file.take(1 << 20).read_to_string(&mut previous)?;
                baseline(&previous, &text, width)
            })
            .transpose()?;
        let mut samples = Vec::with_capacity(RUNS + 1);
        for i in 0..=RUNS {
            let sample = self.sample(|position, ids| {
                winner(seat.feed(position.try_into()?, ids, 1)?, ids, width)
            })?;
            let [a, b, c] = sample.elapsed.map(|d| d.as_nanos());
            if a == 0 || b == 0 || c == 0 {
                return Err("benchmark clock did not advance".into());
            }
            writeln!(text, "{i}\t{a}\t{b}\t{c}\t{:?}", sample.winners).unwrap();
            eprintln!("Run {i} (0 warms up): {a} / {b} / {c} ns");
            samples.push(sample);
        }
        if samples[1..].iter().any(|s| s.winners != samples[0].winners) {
            return Err("benchmark predictions changed between repetitions".into());
        }
        // A diagnostic must never be accepted as a qualified baseline.
        if !qualified {
            text.insert_str(0, "diagnostic-only\n");
        }
        File::create_new(output)?.write_all(text.as_bytes())?;
        let sizes = [self.prompt.len(), self.decode.len(), self.suffix.len()];
        let mut differences = 0;
        if let Some(original) = &base {
            differences = samples[0]
                .winners
                .iter()
                .zip(&original[0].winners)
                .filter(|(a, b)| a != b)
                .count();
            println!(
                "Benchmark predictions differing from baseline: {differences}/{}",
                STEPS + 2
            );
        }
        for (index, phase) in PHASES.into_iter().enumerate() {
            let seconds = median(&samples, index);
            let tokens = sizes[index];
            println!(
                "{phase}: {tokens} supplied tokens, median {seconds:.6} s, {:.2} tokens/s",
                tokens as f64 / seconds
            );
            if let Some(original) = &base
                && qualified
                && differences == 0
            {
                let prior = median(original, index);
                println!(
                    "{phase}: baseline {prior:.6} s, elapsed change {:+.2}%",
                    100. * (seconds / prior - 1.)
                );
            }
        }
        if differences != 0 {
            return Err("saved the measurements but benchmark winners differ".into());
        }
        Ok(())
    }
}

fn median(samples: &[Sample], phase: usize) -> f64 {
    let mut times = std::array::from_fn::<_, RUNS, _>(|i| samples[i + 1].elapsed[phase]);
    times.sort_unstable();
    times[RUNS / 2].as_secs_f64()
}

// Compare the complete request transcript, not just a claimed digest.
fn baseline(previous: &str, expected: &str, width: usize) -> Result<Vec<Sample>> {
    let mut rows = previous
        .strip_prefix(expected)
        .ok_or("benchmark inputs do not match the baseline")?
        .lines();
    let mut samples: Vec<Sample> = Vec::new();
    for i in 0..=RUNS {
        let mut row = rows.next().ok_or("missing baseline run")?.split('\t');
        if row.next().ok_or("missing index")?.parse::<usize>()? != i {
            return Err("wrong baseline run index".into());
        }
        let mut elapsed = [Duration::ZERO; 3];
        for time in &mut elapsed {
            *time = Duration::from_nanos(row.next().ok_or("missing duration")?.parse()?);
            if time.is_zero() {
                return Err("zero baseline duration".into());
            }
        }
        let winners = row
            .next()
            .and_then(|s| s.strip_prefix('['))
            .and_then(|s| s.strip_suffix(']'))
            .ok_or("missing baseline winners")?
            .split(", ")
            .map(str::parse::<u32>)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if row.next().is_some()
            || winners.len() != STEPS + 2
            || winners.iter().any(|&id| id as usize >= width)
            || samples.first().is_some_and(|s| s.winners != winners)
        {
            return Err("incomplete or inconsistent baseline predictions".into());
        }
        samples.push(Sample { elapsed, winners });
    }
    if rows.next().is_some() {
        return Err("extra baseline rows".into());
    }
    Ok(samples)
}

fn winner(next: Next, ids: &[u32], width: usize) -> Result<u32> {
    if let [best] = next.candidates.as_slice()
        && next.tokens == ids
        && next.waiting.is_empty()
        && next.logits.is_empty()
        && (best.id as usize) < width
        && best.logit.is_finite()
        && best.logit == next.max
    {
        return Ok(best.id);
    }
    Err("invalid top-one response to a benchmark feed".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::api::inference::Candidate;

    #[test]
    fn score_replay_catches_a_changed_nonwinner_and_a_bad_restore() -> Result {
        let plan = Plan::new(Output::Scores(PathBuf::new()), &[0, 1, 2, 3], 8, 3, 13)?;
        let report = |second: f32, cold: f32| {
            plan.score_report("inputs", 2, |at, ids| {
                Ok(vec![
                    2.,
                    if at == 0 && ids.len() == 13 {
                        cold
                    } else {
                        second
                    },
                ])
            })
        };
        let reference = report(1., 1.)?;
        assert_eq!(reference.lines().count(), STEPS + 4);
        assert_ne!(reference, report(0., 0.)?);
        assert_ne!(report(0., 0.)?, report(-0., -0.)?);
        assert!(report(1., 0.).is_err());
        assert!(report(f32::NAN, f32::NAN).is_err());
        Ok(())
    }

    #[test]
    fn matching_inputs_and_three_complete_runs_are_required() -> Result {
        let mut text = String::from("inputs\n");
        for (i, ns) in [999, 70, 30, 50].into_iter().enumerate() {
            writeln!(text, "{i}\t{ns}\t2\t3\t{:?}", vec![1; STEPS + 2])?;
        }
        assert_eq!(median(&baseline(&text, "inputs\n", 2)?, 0), 50e-9);
        assert!(baseline(&text, "other\n", 2).is_err());
        assert!(baseline(&text, "inputs\n", 1).is_err());
        for broken in [
            format!("diagnostic-only\n{text}"),
            text.replace("70", "0"),
            text.replace("70", "NaN"),
            text.replacen("[1", "[0", 1),
            text.lines().take(4).collect::<Vec<_>>().join("\n"),
            format!("{text}extra\n"),
        ] {
            assert!(baseline(&broken, "inputs\n", 2).is_err());
        }
        Ok(())
    }

    #[test]
    fn changing_the_winner_never_changes_the_work() -> Result {
        let plan = Plan::new(Output::Timings(PathBuf::new()), &[0, 1, 2, 3], 8, 3, 13)?;
        let replay = |winner| -> Result<Vec<Vec<u32>>> {
            let mut prefixes = Vec::new();
            let mut held = Vec::new();
            let sample = plan.sample(|at, ids| {
                assert!(at <= held.len());
                held.truncate(at);
                held.extend_from_slice(ids);
                prefixes.push(held.clone());
                Ok(winner)
            })?;
            assert_eq!(sample.winners, vec![winner; STEPS + 2]);
            Ok(prefixes)
        };
        let inputs = replay(2)?;
        assert_eq!(inputs, replay(3)?);
        assert_eq!(inputs.len(), STEPS + 3);
        assert_ne!(inputs[0][0], inputs[1][0]);
        assert_eq!(inputs[1], plan.prompt);
        for n in 1..=STEPS {
            assert_eq!(
                inputs[1 + n],
                [&plan.prompt[..], &plan.decode[..n]].concat()
            );
        }
        let end = inputs.last().unwrap();
        assert_eq!(end.len(), 13);
        assert_eq!(end[..3], plan.prompt[..3]);
        assert_ne!(end[3], plan.prompt[3]);
        Ok(())
    }

    #[test]
    fn reject_a_false_rewind_or_an_oversized_feed() -> Result {
        let new =
            |source: &[u32], keep| Plan::new(Output::Timings(PathBuf::new()), source, 8, keep, 41);
        assert!(new(&[], 3).is_err());
        assert!(new(&[1], 3).is_err());
        assert!(new(&[1, 2], 8).is_err());
        let plan = new(&[0, 1], 3)?;
        let shape = Shape {
            vocabulary: 2,
            width: 3,
            layers: 1,
            context: 41,
        };
        plan.check(shape)?;
        assert!(
            plan.check(Shape {
                context: 40,
                ..shape
            })
            .is_err()
        );
        assert!(
            plan.check(Shape {
                vocabulary: 1,
                ..shape
            })
            .is_err()
        );
        assert_ne!(plan.inputs("a", 41), plan.inputs("b", 41));
        assert_ne!(plan.inputs("a", 41), plan.inputs("a", 42));
        Ok(())
    }

    #[test]
    fn require_one_finite_winner_and_the_exact_acknowledgement() -> Result {
        let mut next = Next {
            tokens: vec![1],
            candidates: vec![Candidate { id: 1, logit: 3. }],
            max: 3.,
            ..Default::default()
        };
        assert_eq!(winner(next.clone(), &[1], 2)?, 1);
        assert!(winner(next.clone(), &[0], 2).is_err());
        assert!(winner(next.clone(), &[1], 1).is_err());
        next.candidates[0].logit = f32::NAN;
        assert!(winner(next.clone(), &[1], 2).is_err());
        next.candidates.clear();
        assert!(winner(next, &[1], 2).is_err());
        Ok(())
    }
}
