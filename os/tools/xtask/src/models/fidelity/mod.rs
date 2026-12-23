// SPDX-License-Identifier: MPL-2.0

//! The same ID prefix, every prediction block and all vocabulary scores.

pub mod fixture;
#[cfg(test)]
mod tests;

use std::{fs, path::PathBuf, process::Command};

use gguf::{Header, Value};
use transformer::{
    Transformer,
    hybrid::{self, Hybrid},
    nemochonk::{self, Cpu, Decoder, Layout},
};

pub use transformer::fidelity::PROMPTS;
use transformer::fidelity::{
    self, BOUND, CONTEXT, Parts, Prediction, REFERENCE, Result, STEPS, Shape, TIE, Verdict, parse,
    verdict,
};

fn reference(paths: &[PathBuf], architecture: &str, prompt: &str) -> Result<Vec<u8>> {
    let mut command = Command::new("docker");
    command.args([
        "run",
        "--rm",
        "--platform",
        "linux/arm64",
        "--pull=never",
        "--network=none",
        "--cpus=1",
    ]);
    let mut first = None;
    for path in paths {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid model name")?;
        let target = format!("/models/{name}");
        let source = path.canonicalize()?;
        command.arg("--mount").arg(format!(
            "type=bind,source={},target={target},readonly",
            source.display()
        ));
        first.get_or_insert(target);
    }
    let out = command
        .args([
            "--entrypoint",
            "/usr/bin/python3",
            REFERENCE,
            "-B",
            "-c",
            include_str!("reference.py"),
            &first.ok_or("no model")?,
            architecture,
            prompt,
            &STEPS.to_string(),
        ])
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "reference exited with {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(out.stdout)
}

enum Engine {
    Dense(Box<Transformer>),
    Hybrid(Box<Hybrid<Parts>>),
    Nano(Box<Decoder<Cpu<fs::File>>>),
}

impl Engine {
    fn load(header: &Header, parts: Parts) -> Result<(Self, Shape)> {
        if nemochonk::is(header) {
            let layout = Layout::read(header, parts.length)?;
            let shape = Shape::nano(&layout, layout.vocabulary)?;
            let model = Decoder::new(layout, parts.nano_cpu(1)?);
            return Ok((Self::Nano(Box::new(model)), shape));
        }
        if hybrid::is(header) {
            let model = Hybrid::load(header, parts.length, CONTEXT, parts, 1)?;
            let streams = header
                .get("qwen4exp.hyper_connection.count")
                .and_then(Value::as_u64)
                .ok_or("missing stream count")? as usize;
            let shape = Shape {
                vocabulary: model.config.vocabulary,
                layers: model.config.layers,
                width: streams * model.config.embedding,
                context: model.config.context,
            };
            return Ok((Self::Hybrid(Box::new(model)), shape));
        }
        use transformer::hybrid::Storage;
        let file = parts.read(0..parts.length)?;
        let model = Transformer::with_threads(header, file, CONTEXT, 1)?;
        let shape = Shape {
            vocabulary: model.config.vocabulary,
            layers: model.config.layers,
            width: model.config.embedding,
            context: model.config.context,
        };
        Ok((Self::Dense(Box::new(model)), shape))
    }
}

impl fidelity::Engine for Engine {
    fn prompt(
        &mut self,
        tokens: &[u32],
        observe: &mut dyn FnMut(usize, &[f32]),
    ) -> Result<Vec<f32>> {
        match self {
            Self::Nano(m) => m.prompt(tokens, observe),
            _ => fidelity::sequential_prompt(self, tokens, observe),
        }
    }

    fn step(
        &mut self,
        token: u32,
        position: usize,
        observe: &mut dyn FnMut(usize, &[f32]),
    ) -> Result<Vec<f32>> {
        Ok(match self {
            Self::Dense(m) => m.forward_observed(token, position, observe).to_vec(),
            Self::Hybrid(m) => m.step(token, observe)?.to_vec(),
            Self::Nano(m) => fidelity::Engine::step(m.as_mut(), token, position, observe)?,
        })
    }
}

fn replay(
    model: &mut Engine,
    prompt: &[u32],
    trace: &[Prediction],
    required: usize,
) -> Result<Verdict> {
    let report = fidelity::compare(
        model,
        fidelity::Coverage::LayersAndLogits,
        prompt,
        trace,
        required,
    )?;
    eprintln!("{report:?}");
    Ok(report.verdict)
}

/// Only pass the reference a complete set of verified inputs. A qualification
/// attempt against cached parts must never fetch or replace one on failure.
pub fn pinned(
    directory: &std::path::Path,
    pins: &[(&str, &str)],
    digest: impl Fn(&std::path::Path) -> Result<String>,
) -> Result<Vec<PathBuf>> {
    if pins.is_empty() {
        return Err("missing model pins".into());
    }
    pins.iter()
        .map(|&(url, expected)| {
            let path = directory.join(url.rsplit('/').next().unwrap());
            if !path.is_file() || digest(&path)? != expected {
                return Err(format!("expected {} with SHA-256 {expected}", path.display()).into());
            }
            eprintln!("{} sha256:{expected}", path.display());
            Ok(path)
        })
        .collect()
}

pub fn check(paths: &[PathBuf], name: &str) -> Result {
    let (header, parts) = Parts::open(paths)?;
    let vocabulary = tokenizer::Tokenizer::new(&header)?;
    let architecture = header
        .get("general.architecture")
        .and_then(Value::as_str)
        .ok_or("missing architecture")?;
    eprintln!("{name}, {architecture}, reference {REFERENCE}, bound {BOUND}, tie below {TIE}");
    // The reference exits before Rust loads resident matrices. Each prompt
    // has independent state, including the hybrid's recurrent history.
    let mut result = Verdict::Agree;
    for prompt in PROMPTS {
        eprintln!("{name}: {prompt:?}");
        let mut given = Vec::new();
        if vocabulary.add_bos {
            given.push(vocabulary.bos);
        }
        given.extend(vocabulary.encode_plain(prompt));
        let bytes = reference(paths, architecture, prompt)?;
        let (mut model, shape) = Engine::load(&header, parts.clone())?;
        if shape.vocabulary != vocabulary.len() {
            return Err("embedding and tokenizer vocabulary sizes differ".into());
        }
        let trace = parse(&bytes, &given, shape, STEPS)?;
        drop(bytes);
        let verdict = replay(&mut model, &given, &trace, STEPS)?;
        result = verdict::combine(result, verdict);
    }
    if result == Verdict::Reject {
        return Err("incomplete comparison".into());
    }
    eprintln!(
        "{name}: {result:?} across {} predictions",
        STEPS * PROMPTS.len()
    );
    Ok(())
}

/// Only the independent runtime generates expected values. Check the model
/// layout and every frame here without running a native prediction.
pub fn export(paths: &[PathBuf], pins: &[(&str, &str)], output: &std::path::Path) -> Result {
    use std::io::Write;
    use transformer::hybrid::Storage;

    if output.exists() || paths.len() != pins.len() {
        return Err("expected a new trace path and all model parts".into());
    }
    let (header, parts) = Parts::open(paths)?;
    let vocabulary = tokenizer::Tokenizer::new(&header)?;
    let (architecture, shape) = if nemochonk::is(&header) {
        let layout = Layout::read(&header, parts.length)?;
        (
            nemochonk::ARCHITECTURE,
            Shape::nano(&layout, vocabulary.len())?,
        )
    } else if hybrid::is(&header) {
        let weights =
            hybrid::Weights::read(&header, parts.length, CONTEXT, &mut |r| parts.read(r))?;
        (
            hybrid::ARCHITECTURE,
            Shape::hybrid(&weights, vocabulary.len())?,
        )
    } else {
        return Err("reference export requires Qwen4 or Nano".into());
    };
    let digests: Vec<_> = pins.iter().map(|&(_, digest)| digest).collect();
    let bytes = fidelity::bundle::encode(&digests, |prompt| {
        let mut given = Vec::new();
        if vocabulary.add_bos {
            given.push(vocabulary.bos);
        }
        given.extend(vocabulary.encode_plain(prompt));
        let bytes = reference(paths, architecture, prompt)?;
        parse(&bytes, &given, shape, STEPS)?;
        Ok(bytes)
    })?;
    let mut file = fs::File::create_new(output)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(())
}
