// SPDX-License-Identifier: MPL-2.0

//! The GPU helper: the inference plugin's models run on the Jetson's GPU.
//! It lives in the CUDA extension, beside NVIDIA's libcuda and the glibc
//! that needs, and runs as its own user, `cuda`, in the GPU's device group,
//! started through the extension's own loader:
//!
//! ```text
//! <root>/lib/ld-linux-aarch64.so.1 --library-path <root>/lib:<root>/lib/nvidia <root>/bin/gpu <root>
//! ```
//!
//! It serves the offload protocol (`src/inference/lib/offload`) on
//! `offload::SOCKET`, to the inference plugin's user alone, which the
//! kernel names for each connection (`SO_PEERCRED`). A connection holds a
//! model: `Load` reads its file from the models partition, at the offset
//! and length the plugin gives, onto the GPU; each `Forward` runs a token
//! there with our kernels (`src/inference/cuda/kernels.ptx`, compiled for the
//! GPU into `<root>/share/kernels.cubin`) and answers the logits. The
//! plugin keeps the tokenizer, the sampler and the chat.
//!
//! It checks every kernel against the CPU as it starts, and serves only
//! if they hold. `gpu <root> check [<sha256> [<tokens>]]` checks them and
//! stops; given a model on the partition by its SHA-256, it also runs that
//! model on the GPU and the CPU, 16 tokens unless told, and compares their
//! logits at each.

mod activation;
mod attention;
mod check;
mod hybrid;
mod launch;
mod listener;
mod model;
mod nano;
mod ordered;
mod recurrent;
mod sequences;

use std::{
    fs, io,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use offload::Request;

use model::{Kernels, Model, Source, Stopwatch};

/// Where model files are: the partition labeled `models`, read only.
const MODELS: &str = "/dev/disk/by-partlabel/models";

const USAGE: &str = "gpu: usage: gpu <the CUDA extension's root> [check [<sha256> [<tokens>]]]";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (root, checking) = match &args[..] {
        [root] => (PathBuf::from(root), None),
        [root, check, rest @ ..] if check == "check" && rest.len() <= 2 => {
            (PathBuf::from(root), Some(rest.to_vec()))
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    let cubin = match fs::read(root.join("share/kernels.cubin")) {
        Ok(cubin) => Arc::new(cubin),
        Err(err) => {
            eprintln!("gpu: reading the kernels: {err}");
            std::process::exit(1);
        }
    };
    // The GPU must answer, and its kernels match the CPU, before it
    // takes any model.
    let context = match cuda::Context::new(0) {
        Ok(context) => context,
        Err(err) => {
            eprintln!("gpu: the GPU: {err}");
            std::process::exit(1);
        }
    };
    let kernels = match Kernels::load(&context, &cubin) {
        Ok(kernels) => kernels,
        Err(err) => {
            eprintln!("gpu: loading the kernels: {err}");
            std::process::exit(1);
        }
    };
    match check::kernels(&context, &kernels) {
        Ok(lines) => {
            for line in lines {
                println!("gpu: {line}");
            }
            println!("gpu: every kernel matches the CPU");
        }
        Err(err) => {
            eprintln!("gpu: {err}");
            std::process::exit(1);
        }
    }
    // The hybrid's kernels on their own: if they don't hold, the GPU still
    // takes the other models, and says why it refuses a hybrid.
    let hybrid = match check::hybrid_kernels(&context, &kernels) {
        Ok(lines) => {
            for line in lines {
                println!("gpu: {line}");
            }
            println!("gpu: every hybrid kernel matches the CPU");
            None
        }
        Err(err) => {
            eprintln!("gpu: no hybrid model loads: {err}");
            Some(err)
        }
    };
    let hybrid = Arc::new(hybrid);
    drop(kernels);
    if let Some(rest) = checking {
        if let Err(err) = check_model(&context, &cubin, &rest) {
            eprintln!("gpu: {err}");
            std::process::exit(1);
        }
        return;
    }
    listener::listen(|stream| {
        let cubin = cubin.clone();
        let hybrid = hybrid.clone();
        thread::spawn(move || {
            if let Err(err) = serve(stream, &cubin, &hybrid) {
                eprintln!("gpu: a connection: {err}");
            }
        });
    });
}

/// Checks the model `rest` names by its SHA-256, if it names one.
fn check_model(context: &cuda::Context, cubin: &[u8], rest: &[String]) -> Result<(), String> {
    let Some(sha256) = rest.first() else {
        return Ok(());
    };
    let tokens = match rest.get(1) {
        Some(n) => n.parse().map_err(|_| USAGE.to_owned())?,
        None => 16,
    };
    let sha256: [u8; 32] = (0..32)
        .map(|i| {
            sha256
                .get(2 * i..2 * i + 2)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        })
        .collect::<Option<Vec<u8>>>()
        .filter(|_| sha256.len() == 64)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| format!("{sha256} isn't a SHA-256 in hex"))?;
    let mut partition = fs::File::open(MODELS).map_err(|err| format!("opening {MODELS}: {err}"))?;
    let index = models::read(&mut partition).map_err(|err| format!("reading {MODELS}: {err}"))?;
    let model = index
        .find(&sha256)
        .ok_or("the models partition holds no model with this SHA-256")?;
    let lines = check::model(context, cubin, MODELS, model.offset, model.length, tokens)
        .map_err(|err| err.to_string())?;
    for line in lines {
        println!("gpu: {line}");
    }
    println!("gpu: the model's logits on the GPU match the CPU's");
    Ok(())
}

/// One connection: a `Load`, then `Forward`s, `Prefill`s and `Step`s in
/// its sequences, until the plugin hangs up, which frees the model.
fn serve(mut stream: UnixStream, cubin: &[u8], hybrid: &Option<String>) -> io::Result<()> {
    let context = cuda::Context::new(0).map_err(io::Error::other)?;
    let mut model: Option<Loaded> = None;
    let mut pace = Pace::default();
    while let Some(message) = offload::receive(&mut stream)? {
        let result = match (Request::decode(&message), &mut model) {
            (
                Some(
                    Request::Load {
                        context: tokens,
                        sequences,
                        ..
                    }
                    | Request::LoadMapped {
                        context: tokens,
                        sequences,
                        ..
                    },
                ),
                None,
            ) => {
                // On the models partition, or each part its own device,
                // read through dm-verity: named by its number, so the
                // helper opens nothing but such a device, and only one it
                // was given.
                let parts: Vec<(String, u64, u64)> = match Request::decode(&message) {
                    Some(Request::Load { parts, .. }) => parts
                        .into_iter()
                        .map(|(offset, length)| (MODELS.to_owned(), offset, length))
                        .collect(),
                    Some(Request::LoadMapped { parts, .. }) => parts
                        .into_iter()
                        .map(|(minor, length)| (format!("/dev/dm-{minor}"), 0, length))
                        .collect(),
                    _ => Vec::new(),
                };
                let started = Instant::now();
                let window = sequences::Window::new(tokens, sequences);
                Loaded::load(&context, cubin, &parts, window, hybrid).map(|mut loaded| {
                    for (device, offset, length) in &parts {
                        println!("gpu: loaded {length} bytes at {offset} of {device}");
                    }
                    println!(
                        "gpu: the model loaded in {:.1} s",
                        started.elapsed().as_secs_f64()
                    );
                    let kept = loaded.grow(&context, window.seats);
                    let answer = offload::Loaded {
                        vocabulary: loaded.vocabulary() as u32,
                        context: loaded.context() as u32,
                        sequences: kept as u32,
                        batch: loaded.batch_size() as u32,
                        bytes_per_sequence: loaded.bytes_per_sequence(),
                    };
                    println!(
                        "gpu: {kept} sequences of {} asked for, {} MiB each",
                        sequences.max(1),
                        answer.bytes_per_sequence >> 20
                    );
                    // Report the same budget a subsequent load will see, after
                    // reserving every conversation for this model.
                    if let Ok((free, _)) = context.memory() {
                        println!("gpu: {free} bytes available after loading the model");
                    }
                    model = Some(loaded);
                    answer.encode()
                })
            }
            (Some(Request::Load { .. } | Request::LoadMapped { .. }), Some(_)) => {
                Err("this connection holds a model already".to_owned())
            }
            (
                Some(Request::Forward {
                    sequence,
                    token,
                    position,
                    top,
                    temperature,
                }),
                Some(model),
            ) => model.select(sequence).and_then(|()| {
                // The logits whole, or only the likeliest, which spares the
                // plugin reading and sorting the whole vocabulary.
                model.generate(&context, &mut pace, token, position, |logits| match top {
                    0 => logits.iter().flat_map(|l| l.to_le_bytes()).collect(),
                    top => offload::select(logits, top as usize, temperature).encode(),
                })
            }),
            (Some(Request::Step { tokens }), Some(model)) => {
                // A forward a sequence, in order, for now.
                let tops = tokens
                    .iter()
                    .map(|entry| {
                        model.select(entry.sequence)?;
                        model.generate(&context, &mut pace, entry.token, entry.position, |logits| {
                            offload::select(logits, entry.top.max(1) as usize, entry.temperature)
                        })
                    })
                    .collect::<Result<Vec<_>, String>>();
                tops.map(|tops| offload::steps(&tops))
            }
            (
                Some(Request::Prefill {
                    sequence,
                    start,
                    top,
                    temperature,
                    tokens,
                }),
                Some(model),
            ) => model.select(sequence).and_then(|()| {
                let started = Instant::now();
                // The wall clock covers short prompts and trailing batches too.
                let mut watch = model.watch(
                    &context,
                    matches!(model, Loaded::Nano(_)) || tokens.len() >= model.batch_size(),
                );
                let logits = model.prefill(&context, &tokens, start, &mut watch)?;
                let answer = match top {
                    0 => logits.iter().flat_map(|l| l.to_le_bytes()).collect(),
                    top => offload::select(logits, top as usize, temperature).encode(),
                };
                let ms = started.elapsed().as_secs_f64() * 1e3;
                println!(
                    "gpu: a prompt of {} tokens in {ms:.0} ms, {:.1} ms each",
                    tokens.len(),
                    ms / tokens.len().max(1) as f64
                );
                if let Some(steps) = steps(&watch, 1) {
                    if matches!(model, Loaded::Nano(_)) {
                        println!("gpu: prompt stages, wall ms: {steps}");
                    } else {
                        println!(
                            "gpu: its first {} tokens' steps, ms: {steps}",
                            model.batch_size()
                        );
                    }
                }
                Ok(answer)
            }),
            (Some(Request::Capture { sequence, tokens }), Some(model)) => {
                model.select(sequence).map(|()| {
                    let free = context.memory().map_or(0, |(free, _)| free);
                    let saved = match model {
                        Loaded::Nano(m) => {
                            m.capture_prefix(&tokens, free.saturating_sub(sequences::ROOM))
                        }
                        _ => false,
                    };
                    vec![u8::from(saved)]
                })
            }
            (Some(Request::Restore { sequence, tokens }), Some(model)) => {
                model.select(sequence).map(|()| {
                    let restored = match model {
                        Loaded::Nano(m) => m.restore_prefix(&tokens),
                        _ => false,
                    };
                    vec![u8::from(restored)]
                })
            }
            (Some(Request::Sequences { count }), Some(model)) => {
                let kept = model.keep_sequences(&context, count as usize);
                println!("gpu: {kept} sequences of {count} asked for");
                Ok(offload::Loaded {
                    vocabulary: model.vocabulary() as u32,
                    context: model.context() as u32,
                    sequences: kept as u32,
                    batch: model.batch_size() as u32,
                    bytes_per_sequence: model.bytes_per_sequence(),
                }
                .encode())
            }
            (Some(Request::Logits { sequence }), Some(model)) => model
                .select(sequence)
                .map(|()| model.last().iter().flat_map(|l| l.to_le_bytes()).collect()),
            (
                Some(
                    Request::Forward { .. }
                    | Request::Logits { .. }
                    | Request::Prefill { .. }
                    | Request::Step { .. }
                    | Request::Capture { .. }
                    | Request::Restore { .. }
                    | Request::Sequences { .. },
                ),
                None,
            ) => Err("no model is loaded".to_owned()),
            (None, _) => Err("a request the GPU helper doesn't know".to_owned()),
        };
        offload::send(&mut stream, &offload::answer(&result))?;
    }
    Ok(())
}

/// The watch's steps and their milliseconds, to `digits` places, if it
/// timed any.
fn steps(watch: &Stopwatch, digits: usize) -> Option<String> {
    let events;
    let spent = if watch.wall.elapsed().is_empty() {
        events = match watch.spent() {
            Ok(spent) => spent,
            Err(err) => return Some(format!("not read: {err}")),
        };
        &events
    } else {
        watch.wall.elapsed()
    };
    let steps: Vec<String> = spent
        .iter()
        .map(|(step, spent)| format!("{step} {:.digits$}", spent.as_secs_f64() * 1e3))
        .collect();
    (!steps.is_empty()).then(|| steps.join(", "))
}

/// Dispatch by the architecture validated against the tensor directory.
enum Loaded {
    Transformer(Box<Model>),
    Hybrid(Box<hybrid::Model>),
    Nano(Box<transformer::nemochonk::Model<nano::Device>>),
}

impl Loaded {
    /// The model whose files are `parts` on the models partition.
    fn load(
        context: &cuda::Context,
        cubin: &[u8],
        parts: &[(String, u64, u64)],
        window: sequences::Window,
        hybrid: &Option<String>,
    ) -> Result<Loaded, String> {
        let (mut source, header) = Source::open(parts)?;
        if transformer::nemochonk::is(&header) {
            use transformer::{context::Cache, nemochonk};
            let layout =
                nemochonk::Layout::read(&header, source.length).map_err(|err| err.to_string())?;
            let limit = layout.context;
            window.check(limit, limit)?;
            // A GB10 shares memory with the kernel. Leave room for the
            // loader, CPU verification, cache and other resident models.
            let free = context.memory().map_err(|e| e.to_string())?.0;
            let budget = free
                .saturating_sub(sequences::ROOM)
                .saturating_sub(source.length);
            let capacity =
                Cache::nemochonk(&layout).select(window.tokens, limit, budget, window.seats)?;
            let kernels = Kernels::load(context, cubin).map_err(|e| e.to_string())?;
            let weights = nano::Device::load(context, kernels, &layout, &mut source, capacity)?;
            // Account for actual scratch allocations before reserving the
            // seats. Preserve the full safety margin even with one seat.
            let free = context.memory().map_err(|e| e.to_string())?.0;
            let tokens = Cache::nemochonk(&layout).select(
                window.tokens,
                capacity,
                free.saturating_sub(sequences::ROOM),
                window.seats,
            )?;
            let mut model =
                nemochonk::Model::new(layout, weights, tokens).map_err(|e| e.to_string())?;
            // One transition exercises the recurrent state created by BOS.
            // Drop every token before the connection can serve a user.
            for line in check::check_nano(&mut model, &mut source, &header, tokens.min(2))? {
                println!("gpu: {line}");
            }
            return Ok(Loaded::Nano(Box::new(model)));
        }
        let is_hybrid = transformer::hybrid::is(&header);
        if let (true, Some(why)) = (is_hybrid, hybrid) {
            return Err(format!(
                "the GPU's hybrid kernels don't match the CPU: {why}"
            ));
        }
        Ok(if is_hybrid {
            Loaded::Hybrid(Box::new(hybrid::Model::load(
                context,
                cubin,
                (source, &header),
                window,
            )?))
        } else {
            Loaded::Transformer(Box::new(Model::load_from(
                context,
                cubin,
                (source, &header),
                window,
            )?))
        })
    }

    fn vocabulary(&self) -> usize {
        match self {
            Loaded::Transformer(m) => m.vocabulary(),
            Loaded::Hybrid(m) => m.vocabulary(),
            Loaded::Nano(m) => m.vocabulary(),
        }
    }

    fn context(&self) -> usize {
        match self {
            Loaded::Transformer(m) => m.context(),
            Loaded::Hybrid(m) => m.context(),
            Loaded::Nano(m) => m.context(),
        }
    }

    /// The most tokens a prompt runs at once, timed step by step.
    fn batch_size(&self) -> usize {
        match self {
            Loaded::Transformer(m) => m.batch_size(),
            Loaded::Hybrid(m) => m.batch_size(),
            Loaded::Nano(_) => model::BATCH,
        }
    }

    fn bytes_per_sequence(&mut self) -> u64 {
        match self {
            Loaded::Transformer(m) => m.bytes_per_sequence(),
            Loaded::Hybrid(m) => m.bytes_per_sequence(),
            Loaded::Nano(m) => m.bytes_per_sequence() as u64,
        }
    }

    /// Sequences up to `wanted`, as many as fit; how many it keeps.
    fn grow(&mut self, context: &cuda::Context, wanted: usize) -> usize {
        match self {
            Loaded::Transformer(m) => m.grow(context, wanted),
            Loaded::Hybrid(m) => m.grow(context, wanted),
            Loaded::Nano(m) => {
                if wanted > m.sequences() {
                    m.release_rewinds();
                }
                let free = context.memory().map_or(0, |(free, _)| free);
                let more = free.saturating_sub(sequences::ROOM) / m.bytes_per_sequence();
                let count = wanted.min(m.sequences().saturating_add(more));
                while m.sequences() < count && m.add().is_ok() {}
                m.sequences()
            }
        }
    }

    /// Keeps `count` sequences, as many as fit; how many it keeps.
    fn keep_sequences(&mut self, context: &cuda::Context, count: usize) -> usize {
        match self {
            Loaded::Transformer(m) => m.keep_sequences(context, count),
            Loaded::Hybrid(m) => m.keep_sequences(context, count),
            Loaded::Nano(m) => {
                m.keep(count);
                self.grow(context, count)
            }
        }
    }

    fn select(&mut self, sequence: u32) -> Result<(), String> {
        match self {
            Loaded::Transformer(m) => m.select(sequence),
            Loaded::Hybrid(m) => m.select(sequence),
            Loaded::Nano(m) => m.select(sequence as usize).map_err(|e| e.to_string()),
        }
    }

    fn last(&self) -> &[f32] {
        match self {
            Loaded::Transformer(m) => m.last(),
            Loaded::Hybrid(m) => m.last(),
            Loaded::Nano(m) => m.last(),
        }
    }

    fn watch<'a>(&self, context: &'a cuda::Context, sample: bool) -> Stopwatch<'a> {
        match self {
            _ if !sample => Stopwatch::default(),
            Loaded::Nano(_) => Stopwatch::synchronous(),
            _ => Stopwatch::timing(context).unwrap_or_default(),
        }
    }

    /// Sample one token in each group, including individual tokens
    /// supplied in a multi-sequence step.
    fn generate<T>(
        &mut self,
        context: &cuda::Context,
        pace: &mut Pace,
        token: u32,
        position: u32,
        select: impl FnOnce(&[f32]) -> T,
    ) -> Result<T, String> {
        let started = Instant::now();
        let mut watch = self.watch(context, pace.tokens == 0);
        let logits = match self {
            Loaded::Transformer(m) => m.forward(token, position, &mut watch),
            Loaded::Hybrid(m) => m.forward(token, position, &mut watch),
            Loaded::Nano(_) => self.prefill(context, &[token], position, &mut watch),
        }?;
        let answer = select(logits);
        pace.forwarded(started);
        if let Some(steps) = steps(&watch, 2) {
            if matches!(self, Loaded::Nano(_)) {
                println!("gpu: token stages, wall ms: {steps}");
            } else {
                println!("gpu: a token's steps, ms: {steps}");
            }
        }
        Ok(answer)
    }

    fn prefill(
        &mut self,
        context: &cuda::Context,
        tokens: &[u32],
        start: u32,
        watch: &mut Stopwatch,
    ) -> Result<&[f32], String> {
        match self {
            Loaded::Transformer(m) => m.prefill(tokens, start, watch),
            Loaded::Hybrid(m) => m.prefill(tokens, start, watch),
            Loaded::Nano(m) => {
                let answer =
                    m.prefill_checkpointed(tokens, start as usize, &mut watch.wall, || {
                        context
                            .memory()
                            .map_or(0, |(free, _)| free.saturating_sub(sequences::ROOM))
                    });
                watch.wall.stop();
                answer.map_err(|e| e.to_string())
            }
        }
    }
}

/// How fast tokens go, said every `Pace::EVERY` of them: the time each
/// spent in the helper, the time between them in all (the plugin's sampling
/// and the socket too), and the GPU's clock then.
#[derive(Default)]
struct Pace {
    tokens: u32,
    helper: Duration,
    first: Option<Instant>,
}

impl Pace {
    const EVERY: u32 = 64;
    /// The GPU's clock, in Hz, as its frequency scaling has it.
    const CLOCK: &str = "/sys/class/devfreq/17000000.gpu/cur_freq";

    fn forwarded(&mut self, started: Instant) {
        self.helper += started.elapsed();
        let first = *self.first.get_or_insert(started);
        self.tokens += 1;
        if self.tokens < Self::EVERY {
            return;
        }
        let n = f64::from(self.tokens);
        let clock = fs::read_to_string(Self::CLOCK)
            .ok()
            .and_then(|hz| hz.trim().parse::<f64>().ok())
            .map_or_else(
                || "not known".to_owned(),
                |hz| format!("{:.0} MHz", hz / 1e6),
            );
        println!(
            "gpu: {} tokens, {:.1} ms each in the helper, {:.1} ms each including gaps; clock {clock}",
            self.tokens,
            self.helper.as_secs_f64() * 1e3 / n,
            first.elapsed().as_secs_f64() * 1e3 / n,
        );
        *self = Pace::default();
    }
}
