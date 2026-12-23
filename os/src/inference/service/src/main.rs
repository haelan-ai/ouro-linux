// SPDX-License-Identifier: MPL-2.0

//! The inference plugin: loads the models config names and keeps them
//! ready to run.
//!
//! It owns the `inference` config namespace and its one kind, `Model`,
//! which names a model by the SHA-256 of its GGUF file:
//!
//! ```yaml
//! api:
//!   namespace: inference
//!   kind: Model
//!   version: v1
//!   facet: configuration
//! spec:
//!   name: stories
//!   sha256: cd590644d963867a2b6e5a1107f51fad663c41d79c149fbecbbb1f95fa81f49a
//! ```
//!
//! Model files live on the partition labeled `models`, found through
//! `storage.Partition.v1.state`, each under its SHA-256 (the `models`
//! library). Loading reads the file, checks its SHA-256 through trustd,
//! reads its GGUF header and builds the transformer, on a thread of its
//! own, so a large model never holds up config. Decoders prefer the CUDA
//! extension's GPU helper (`offload::SOCKET`) when available. Encoders
//! run on the CPU. An explicit placement must be satisfied. Each model
//! is published as `inference.Model.v1.state/<name>`:
//!
//! ```text
//! phase=loaded
//! sha256=cd590644…
//! bytes=61493856
//! architecture=llama
//! operation=generate
//! parameters=15191712
//! types=F32
//! context=256
//! placement=cpu
//! source=inference.Model.v1.configuration/stories
//! ```
//!
//! `phase` is `loading`, `loaded` or `failed`, with `reason=` saying why.
//! The namespace's condition `loaded` is true when every model config
//! names is loaded, and names those that aren't.
//!
//! It serves `inference.v1.Inference` on `store::INFERENCE_SOCKET`, which
//! apid passes on. `Generate`, `Chat` and `Seat` reserve a decoder sequence.
//! `Embed` pins an encoder by digest and returns one vector for one text.
//! A loaded encoder publishes `operation=embed` and `dimensions`.

mod files;
mod held;
mod herd;
mod verify;

use std::{
    collections::BTreeMap,
    error::Error,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};

use controller::{Controller, Trigger};
use inference::{
    Chat, NAMESPACE, Placement, Wanted, chat_format, encoded, owner, prefix, to_hex, wanted,
};
use offload::Offloaded;
use store::{
    Collection, INFERENCE_SOCKET, Key, SOCKET,
    api::inference::{
        Candidate, EmbedRequest, Embedding, Feed, GenerateRequest, Next, Reply, Token, Turn,
        Vocabulary, feed::What,
    },
    client::Client,
    server::{self, Models},
};
use tokenizer::Tokenizer;
use transformer::{Sampler, Top, Transformer};

const MODEL_STATE: &str = "inference.Model.v1.state";
const PARTITION_STATE: (&str, &str) = ("storage", "storage.Partition.v1.state");

/// The label of the partition model files live on.
const LABEL: &str = "models";

/// What the controller and the loader share.
#[derive(Default)]
struct Shared {
    /// The models config names and the partition's device, which the
    /// controller sets, and whether they changed since the loader looked.
    wanted: Mutex<(Vec<Wanted>, Option<String>, bool)>,
    changed: Condvar,
    /// Each wanted model's state, as a spec, by name.
    states: Mutex<BTreeMap<String, String>>,
    /// The models loaded, by name. Names for the same file share its
    /// weights, held by one call at a time.
    models: Mutex<BTreeMap<String, Named>>,
    /// When a document last named each file on the partition, in seconds
    /// since 1970: the file used longest ago goes first to make room.
    used: Mutex<BTreeMap<[u8; 32], u64>>,
    /// Held while the partition is written, by the loader or a purge.
    disk: Mutex<()>,
    /// The span of each file being written, by its SHA-256: not listed in
    /// the partition's index until it is whole, and kept clear meanwhile.
    writing: Mutex<BTreeMap<[u8; 32], (u64, u64)>>,
    /// The chunk list of each file a member asked for, by its SHA-256.
    chunks: Mutex<held::Lists>,
    /// How many reads for members each file is in, by its SHA-256: none
    /// is removed to make room until they're done.
    serving: Mutex<BTreeMap<[u8; 32], usize>>,
    /// What wakes the files' writer, once it's running.
    files: Mutex<Option<std::sync::mpsc::Sender<files::Wake>>>,
    /// The record of the partition the files are on, by its ID.
    partition: Mutex<String>,
    /// What runs the controller again, to publish a change.
    trigger: Mutex<Option<Trigger>>,
    /// Each file read through dm-verity, by its SHA-256: its tree's root
    /// and the file holding the tree, kept in its persisted record.
    verity: Mutex<BTreeMap<[u8; 32], inference::Verity>>,
    /// Whether the files' records the node kept have been read back, so
    /// `verity` holds what the history put back; and what wakes those
    /// waiting for it.
    adopted: Mutex<bool>,
    adoption: Condvar,
}

/// Puts `rate`, the tokens a second `model` last answered at, in its
/// state, and publishes it.
fn rated(shared: &Shared, model: &str, rate: Option<f64>) {
    // How many of its conversations are held, and its pace, if it ran:
    // counted and written under the states' lock, so of two at once the
    // later write carries the later count. Locks go states, then models,
    // then a model's places, and nothing takes them the other way.
    let mut states = lock(&shared.states);
    let in_use = lock(&shared.models)
        .get(model)
        .map(|named| named.model.in_use().0);
    if let Some(state) = states.get_mut(model) {
        let mut lines: Vec<String> = state
            .lines()
            .filter(|line| {
                !(line.starts_with("in-use=")
                    || rate.is_some() && line.starts_with("tokens-per-second="))
            })
            .map(str::to_owned)
            .collect();
        lines.extend(in_use.map(|n| format!("in-use={n}")));
        lines.extend(rate.map(|rate| format!("tokens-per-second={}", rate.round() as u64)));
        *state = lines.join("\n");
    }
    drop(states);
    if let Some(trigger) = lock(&shared.trigger).as_ref() {
        trigger.pull();
    }
}

/// A model by its name in config: its system turn, and the model, which
/// names for the same file, placed alike, share.
#[derive(Clone)]
struct Named {
    system: Option<String>,
    model: Arc<Model>,
}

/// One checked model, shared by all its names with matching capacity.
struct Model {
    // Two names may share a loaded model only when they have the same
    // capacity policy, even if automatic sizing happens to match today.
    requested_context: Option<u32>,
    sha256: [u8; 32],
    /// The complete checked identity, including every split file in order.
    parts: Vec<Stored>,
    architecture: String,
    operation: Operation,
    placement: Placement,
    /// Each sequence: who holds it.
    seats: Mutex<Vec<Seated>>,
    /// An automatic CPU decoder loaded before the GPU helper came up
    /// moves to the GPU once the helper serves.
    awaits_gpu: bool,
    freed: std::sync::Condvar,
}

/// Only a decoder holds a conversation or a reusable prefix. Encoding
/// starts from a fresh input at position zero on every call.
enum Operation {
    Encode(Box<inference::encoder::EmbeddingModel>),
    Decode(Box<Decoder>),
}

struct Decoder {
    tokenizer: Tokenizer,
    /// How a person's turn is written for this model, if the node knows
    /// its chat format.
    chat: Option<Chat>,
    /// The weights and every sequence's state; a step takes it, runs in
    /// one sequence, and lets it go, so conversations take turns a step at
    /// a time.
    backend: Mutex<Backend>,
    /// The service checks ownership before asking the helper to restore.
    /// Unloading this model releases both the key and the checkpoint.
    framing: Option<store::api::inference::Prefix>,
    prefix: Mutex<prefix::Cache>,
}

#[derive(Clone, Default)]
struct Seated {
    /// Who holds it now, and since when, in seconds since 1970.
    holder: Option<(String, u64)>,
}

/// One conversation's place on a model, its sequence, held until dropped;
/// what the model's state says of its places follows it both ways.
struct Seat {
    model: Arc<Model>,
    sequence: usize,
    /// Where the model's state is published, and the model's name there.
    shared: Arc<Shared>,
    name: String,
}

impl Drop for Seat {
    fn drop(&mut self) {
        {
            let mut seats = lock(&self.model.seats);
            seats[self.sequence] = Seated { holder: None };
        }
        self.model.freed.notify_one();
        rated(&self.shared, &self.name, None);
    }
}

impl Named {
    /// A sequence of its model's, for `who`, such as "a chat by admin": at
    /// once if one is free, else once one is, saying first, through `waiting`, who holds them all and
    /// for how long, so a call that waits says why instead of nothing.
    fn take(
        &self,
        shared: &Arc<Shared>,
        name: &str,
        who: &str,
        waiting: &mut dyn FnMut(String),
    ) -> Seat {
        let model = &self.model;
        let mut seats = lock(&model.seats);
        let mut said = false;
        let sequence = loop {
            let free = seats.iter().position(|seated| seated.holder.is_none());
            if let Some(sequence) = free {
                break sequence;
            }
            if !said {
                said = true;
                let held: Vec<String> = seats
                    .iter()
                    .filter_map(|seated| seated.holder.clone())
                    .map(|(by, since)| {
                        format!("{by}, for {}", span(files::now().saturating_sub(since)))
                    })
                    .collect();
                waiting(format!(
                    "{name} is busy with {}: this starts once one ends",
                    held.join("; ")
                ));
            }
            seats = model
                .freed
                .wait(seats)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        };
        model.occupy(shared, name, who, seats, sequence)
    }
}

impl Model {
    fn decoder(&self) -> Result<&Decoder, &'static str> {
        match &self.operation {
            Operation::Decode(decoder) => Ok(decoder),
            Operation::Encode(_) => Err("this model encodes text and cannot generate tokens"),
        }
    }

    fn occupy(
        self: &Arc<Self>,
        shared: &Arc<Shared>,
        name: &str,
        who: &str,
        mut seats: MutexGuard<'_, Vec<Seated>>,
        sequence: usize,
    ) -> Seat {
        seats[sequence].holder = Some((who.to_owned(), files::now()));
        let seat = Seat {
            model: Arc::clone(self),
            sequence,
            shared: Arc::clone(shared),
            name: name.to_owned(),
        };
        drop(seats);
        rated(shared, name, None);
        seat
    }

    fn fits(&self, wanted: &Wanted) -> bool {
        (!matches!(self.operation, Operation::Encode(_))
            || inference::encoder::validate(wanted).is_ok())
            && self
                .parts
                .iter()
                .map(|p| p.sha256)
                .eq(wanted.parts.iter().map(|p| p.sha256))
            && wanted.can_use(
                self.sha256,
                self.placement,
                self.requested_context,
                lock(&self.seats).len(),
            )
    }

    /// How many sequences hold a conversation now, of how many.
    fn in_use(&self) -> (usize, usize) {
        let seats = lock(&self.seats);
        (
            seats
                .iter()
                .filter(|seated| seated.holder.is_some())
                .count(),
            seats.len(),
        )
    }
}

/// A model as one conversation runs it: each step takes its weights, runs
/// in the conversation's own sequence, and lets them go.
struct Engine<'a> {
    decoder: &'a Decoder,
    sequence: usize,
}

impl<'a> Engine<'a> {
    fn new(seat: &'a Seat, decoder: &'a Decoder) -> Engine<'a> {
        Engine {
            decoder,
            sequence: seat.sequence,
        }
    }

    fn run<T>(&self, step: impl FnOnce(&mut Backend) -> T) -> T {
        let mut backend = lock(&self.decoder.backend);
        backend.select(self.sequence);
        step(&mut backend)
    }

    fn context(&self) -> usize {
        lock(&self.decoder.backend).context()
    }

    fn top(
        &mut self,
        tokens: &[u32],
        start: usize,
        top: u32,
        temperature: f32,
    ) -> Result<Top, String> {
        self.run(|backend| backend.top(tokens, start, top, temperature))
    }

    fn logits(&mut self) -> Result<Vec<f32>, String> {
        self.run(Backend::logits)
    }

    fn report(&mut self, model: &str) -> Option<f64> {
        lock(&self.decoder.backend).report(model)
    }

    fn emitted(&mut self, spent: Duration) {
        lock(&self.decoder.backend).emitted(spent);
    }
}

/// How long `seconds` is, in a person's words.
fn span(seconds: u64) -> String {
    match seconds {
        0..120 => format!("{seconds} seconds"),
        120..7200 => format!("{} minutes", seconds / 60),
        _ => format!("{} hours", seconds / 3600),
    }
}

type LocalNano =
    transformer::nemochonk::Model<transformer::nemochonk::Cpu<std::io::Cursor<Vec<u8>>>>;

/// Where a model runs: on the GPU, through the GPU helper, which the CUDA
/// extension brings, or else on the CPU.
enum Backend {
    Cpu(Box<Transformer>),
    Nano(Box<LocalNano>),
    /// The helper's model, the time between its answers, and the
    /// sequence its next steps run in.
    Gpu(Offloaded, Between, u32),
}

/// How long a model the GPU couldn't take waits before it's tried again.
const AGAIN: Duration = Duration::from_secs(30);

/// How long a model placed on the GPU waits for the GPU helper's socket
/// before it fails, and is tried again every `AGAIN`.
const HELPER: Duration = Duration::from_secs(60);
/// How often a fetch's progress is published, at most.
const PROGRESS: Duration = Duration::from_secs(1);

/// How often a node waiting in a file's herd asks the cluster again.
const HERD: Duration = Duration::from_secs(5);

/// How many of the likeliest next tokens each step asks for: the GPU
/// answers those, not every token's logit, and a pick nearly always needs
/// no more.
const CANDIDATES: u32 = 64;

/// The time between the GPU's answer and the next step asked of it: what
/// picking a token takes here; and when the first token a token at a time
/// was asked for, so the answers' pace.
#[derive(Default)]
struct Between {
    answered: Option<Instant>,
    total: Duration,
    tokens: u32,
    first: Option<Instant>,
    /// Of `total`: the whole logits read from the GPU, when the likeliest
    /// it answered couldn't say, and how many times.
    logits: Duration,
    reads: u32,
    /// Of `total`: handing each token on, to a chat's caller.
    emitting: Duration,
}

impl Backend {
    /// How many sequences it holds: as many as it reserved room for.
    fn sequences(&self) -> usize {
        match self {
            Backend::Cpu(transformer) => transformer.sequences(),
            Backend::Nano(m) => m.sequences(),
            Backend::Gpu(offloaded, ..) => offloaded.sequences,
        }
    }

    /// Makes `sequence` the one its next steps run in.
    fn select(&mut self, sequence: usize) {
        match self {
            Backend::Cpu(transformer) => transformer.select(sequence),
            Backend::Nano(m) => m
                .select(sequence)
                .expect("seat reserved when the model loaded"),
            Backend::Gpu(_, _, current) => *current = sequence as u32,
        }
    }

    /// The most tokens a sequence holds.
    fn context(&self) -> usize {
        match self {
            Backend::Cpu(transformer) => transformer.config.context,
            Backend::Nano(m) => m.context(),
            Backend::Gpu(offloaded, ..) => offloaded.context,
        }
    }

    /// Runs `tokens` from `start`, and gives the `top` likeliest next
    /// tokens and what picking from them at `temperature` needs; the GPU
    /// answers only those.
    fn top(
        &mut self,
        tokens: &[u32],
        start: usize,
        top: u32,
        temperature: f32,
    ) -> Result<Top, String> {
        let Some((&last, before)) = tokens.split_last() else {
            return Err("nothing to run".to_owned());
        };
        match self {
            Backend::Nano(m) => Ok(transformer::select(
                m.prefill(tokens, start).map_err(|e| e.to_string())?,
                top as usize,
                temperature,
            )),
            Backend::Cpu(transformer) => Ok(transformer::select(
                transformer.prefill(tokens, start),
                top as usize,
                temperature,
            )),
            // A prompt or a turn goes to the GPU whole, in one request,
            // its weights read once a batch; a token of an answer, alone.
            // Between a token and a prompt or turn after it lies what
            // made the turn, such as a tool's answer: not a token's time.
            Backend::Gpu(offloaded, between, sequence) if !before.is_empty() => {
                between.answered = None;
                prefill(offloaded, *sequence, tokens, start, top, temperature)
            }
            Backend::Gpu(offloaded, between, sequence) => {
                if let Some(answered) = between.answered {
                    between.total += answered.elapsed();
                    between.tokens += 1;
                }
                between.first.get_or_insert_with(Instant::now);
                let answer = offloaded.top(*sequence, last, start as u32, top, temperature)?;
                between.answered = Some(Instant::now());
                Ok(answer)
            }
        }
    }

    /// The last step's logits whole, run no more.
    fn logits(&mut self) -> Result<Vec<f32>, String> {
        match self {
            Backend::Cpu(transformer) => Ok(transformer.logits().to_vec()),
            Backend::Nano(m) => Ok(m.last().to_vec()),
            Backend::Gpu(offloaded, between, sequence) => {
                let started = Instant::now();
                let logits = offloaded.logits(*sequence);
                between.logits += started.elapsed();
                between.reads += 1;
                logits
            }
        }
    }

    /// Counts `spent` handing a token on to a chat's caller, a part of
    /// the time between the GPU's answers.
    fn emitted(&mut self, spent: Duration) {
        if let Backend::Gpu(_, between, _) = self {
            between.emitting += spent;
        }
    }

    /// Says, for `model`, how long picking took between the GPU's answers
    /// since it last said, and starts counting again.
    /// And gives the tokens a second the GPU answered a token at a time
    /// since, from the first asked to the last answered, where it did.
    fn report(&mut self, model: &str) -> Option<f64> {
        let Backend::Gpu(_, between, _) = self else {
            return None;
        };
        let mut pace = None;
        if between.tokens > 0 {
            if let (Some(first), Some(answered)) = (between.first, between.answered) {
                let seconds = (answered - first).as_secs_f64();
                pace = (seconds > 0.0).then(|| f64::from(between.tokens + 1) / seconds);
            }
            let per = |d: Duration| d.as_secs_f64() * 1000.0 / f64::from(between.tokens);
            println!(
                "inference: {model}: {} tokens, {:.2} ms a token between the GPU's answer and the next step \
                 (whole logits read {} times, {:.2} ms a token; handing tokens on {:.2} ms a token; the rest {:.2} ms a token){}",
                between.tokens,
                per(between.total),
                between.reads,
                per(between.logits),
                per(between.emitting),
                per(between
                    .total
                    .saturating_sub(between.logits + between.emitting)),
                pace.map_or_else(String::new, |p| format!(", {p:.1} tokens a second"))
            );
        }
        *between = Between::default();
        pace
    }

    fn placement(&self) -> Placement {
        match self {
            Backend::Cpu(_) | Backend::Nano(_) => Placement::Cpu,
            Backend::Gpu(..) => Placement::Gpu,
        }
    }
}

/// Runs `tokens` from `start` in the helper's `sequence`, in calls of at
/// most its `batch` tokens, as it takes them, and gives what the last
/// answers: the `top` likeliest after it.
fn prefill(
    offloaded: &mut Offloaded,
    sequence: u32,
    tokens: &[u32],
    start: usize,
    top: u32,
    temperature: f32,
) -> Result<Top, String> {
    let batch = offloaded.batch.max(1);
    let mut answer = None;
    for (n, chunk) in tokens.chunks(batch).enumerate() {
        let at = (start + n * batch) as u32;
        answer = Some(offloaded.prefill(sequence, chunk, at, top, temperature)?);
    }
    answer.ok_or_else(|| "nothing to run".to_owned())
}

/// Why `model` can't chat.
fn no_chat(model: &str) -> String {
    format!(
        "{model} has no chat format the node knows: chatting takes a model made for it, such as SmolLM2-Instruct"
    )
}

/// Tokens picked at random come from the likeliest whose probabilities
/// add up to this: the long tail, where nonsense starts, is cut.
const TOP_P: f32 = 0.9;

/// The most tokens one answer in a chat takes, unless the caller says.
const ANSWER: usize = 512;

#[derive(Default)]
struct Inference {
    shared: Arc<Shared>,
}

impl Controller for Inference {
    fn name(&self) -> &str {
        "inference"
    }

    /// Config, and the partitions, for the one labeled `models`.
    fn inputs(&self) -> Vec<Collection> {
        let mut inputs = owner().inputs();
        inputs.push(Collection::new(PARTITION_STATE.0, PARTITION_STATE.1));
        inputs
    }

    fn intents(&self) -> Vec<(Collection, String)> {
        owner().intents()
    }

    /// What a model's state says, `bytes` counting up to `size` as it's
    /// fetched.
    fn described(&self) -> Vec<(Collection, String)> {
        let mut described = vec![(Collection::of(MODEL_STATE), inference::model_state_schema())];
        described.extend(owner().described());
        described
    }

    /// Loads on a thread of its own, holding the models it loaded, and runs
    /// the controller again after each change to publish it.
    fn start(&mut self, trigger: Trigger) {
        let inventory = platform::plugin::Inventory::load().unwrap_or_else(|why| {
            println!("inference: refusing the program inventory: {why}");
            std::process::exit(1)
        });
        *lock(&self.shared.trigger) = Some(trigger.clone());
        let shared = Arc::clone(&self.shared);
        let serving = Arc::clone(&self.shared);
        let kept = Arc::clone(&self.shared);
        thread::spawn(move || files::run(&kept));
        let verifying = Arc::clone(&self.shared);
        thread::spawn(move || verify::run(&verifying));
        let holding = Arc::clone(&self.shared);
        thread::spawn(move || held::serve(holding));
        thread::spawn(move || {
            let _ = std::fs::remove_file(INFERENCE_SOCKET);
            let served = std::os::unix::net::UnixListener::bind(INFERENCE_SOCKET)
                // apid relays to it, as its own user.
                .and_then(|listener| {
                    std::fs::set_permissions(
                        INFERENCE_SOCKET,
                        std::os::unix::fs::PermissionsExt::from_mode(0o666),
                    )?;
                    Ok(listener)
                })
                .and_then(|listener| {
                    server::serve_node_inference(
                        Served(serving),
                        listener,
                        platform::syscall::identity::users::API,
                        &inventory,
                    )
                });
            if let Err(err) = served {
                println!("inference: serving {INFERENCE_SOCKET} failed: {err}");
            }
        });
        thread::spawn(move || {
            // A file stays when its document goes, cached for when one
            // names it again: it goes only when a new one needs its room.
            loop {
                // A model the GPU couldn't take, as while another program
                // holds it, is tried again a while later.
                let mut again = false;
                let (wanted, device) = {
                    let mut wanted = lock(&shared.wanted);
                    wanted.2 = false;
                    (wanted.0.clone(), wanted.1.clone())
                };
                // A name kept for the same file, placed where it may be,
                // keeps its weights, and takes its document's system turn as
                // it is now.
                // One on the CPU only because the GPU's helper wasn't
                // serving goes, to load again on the GPU, once it serves and
                // no one is using it; until then it's looked at again.
                let helper = Path::new(offload::SOCKET).exists();
                lock(&shared.models).retain(|name, named| {
                    if named.model.awaits_gpu {
                        let idle = lock(&named.model.seats)
                            .iter()
                            .all(|seat| seat.holder.is_none());
                        if !helper || !idle {
                            again = true;
                        } else {
                            println!(
                                "inference: moving {name} to the GPU, whose helper serves now"
                            );
                            return false;
                        }
                    }
                    match wanted
                        .iter()
                        .find(|w| &w.name == name && named.model.fits(w))
                    {
                        Some(model) => {
                            named.system.clone_from(&model.system);
                            true
                        }
                        None => false,
                    }
                });
                lock(&shared.states).retain(|name, _| wanted.iter().any(|w| &w.name == name));
                for model in &wanted {
                    if lock(&shared.models).contains_key(&model.name) {
                        continue;
                    }
                    // Another name for the same file shares its weights, if
                    // they're placed where this one may be.
                    let sharing = lock(&shared.models)
                        .iter()
                        .find(|(_, named)| named.model.fits(model))
                        .map(|(name, named)| (name.clone(), Arc::clone(&named.model)));
                    if let Some((other, shared_model)) = sharing {
                        let named = Named {
                            system: model.system.clone(),
                            model: shared_model,
                        };
                        lock(&shared.models).insert(model.name.clone(), named);
                        let state = lock(&shared.states).get(&other).cloned();
                        if let Some(state) = state {
                            lock(&shared.states).insert(model.name.clone(), state);
                        }
                        println!("inference: {} shares {other}'s weights", model.name);
                        continue;
                    }
                    let sha256 = to_hex(&model.sha256);
                    let set = |state: String| {
                        lock(&shared.states).insert(model.name.clone(), state);
                    };
                    set(format!("phase=loading\nsha256={sha256}"));
                    if !trigger.pull() {
                        return;
                    }
                    // A file the partition hasn't got comes from the
                    // document's URL first.
                    if let Some(device) = device.as_deref() {
                        let mut shown: Option<std::time::Instant> = None;
                        let parts = model.parts.len();
                        let mut progress = |part: usize, bytes: u64, size: Option<u64>| {
                            // At most once a second, so a client showing it
                            // moves smoothly and works out a true rate, and
                            // when it's whole.
                            let whole = size.is_some_and(|size| bytes >= size);
                            if whole || shown.is_none_or(|at| at.elapsed() >= PROGRESS) {
                                shown = Some(std::time::Instant::now());
                                let size = size.map(|s| format!("\nsize={s}")).unwrap_or_default();
                                set(format!(
                                    "phase=fetching\nsha256={sha256}\nparts={parts}\npart={}\nbytes={bytes}{size}",
                                    part + 1
                                ));
                                trigger.pull();
                            }
                        };
                        if let Err(err) = ensure(&shared, device, model, &wanted, &mut progress) {
                            println!("inference: fetching {} failed: {err}", model.name);
                            set(format!("phase=failed\nsha256={sha256}\nreason={err}"));
                            continue;
                        }
                    }
                    // Fetched, or there already: loading it, which for a
                    // large file takes a while (its hash, then the GPU).
                    set(format!("phase=loading\nsha256={sha256}"));
                    if !trigger.pull() {
                        return;
                    }
                    let state = match device.as_deref().map(|device| load(&shared, device, model)) {
                        Some(Ok((loaded, facts))) => {
                            println!("inference: loaded {} ({sha256})", model.name);
                            let named = Named {
                                system: model.system.clone(),
                                model: Arc::new(loaded),
                            };
                            lock(&shared.models).insert(model.name.clone(), named);
                            format!(
                                "phase=loaded\nsha256={sha256}\nparts={}\n{facts}",
                                model.parts.len()
                            )
                        }
                        Some(Err(err)) => {
                            println!("inference: loading {} failed: {err}", model.name);
                            let err = err.to_string();
                            // The GPU may take it later: its helper starts
                            // with the node, maybe after this first try.
                            if err.contains("the GPU can't take it")
                                || err.contains("GPU helper isn't running")
                            {
                                again = true;
                                format!(
                                    "phase=failed\nsha256={sha256}\nreason={err}; trying again every {} s",
                                    AGAIN.as_secs()
                                )
                            } else {
                                format!("phase=failed\nsha256={sha256}\nreason={err}")
                            }
                        }
                        None => format!(
                            "phase=failed\nsha256={sha256}\nreason=there's no partition labeled {LABEL}"
                        ),
                    };
                    set(state);
                }
                // Every file a document names is in use now.
                let now = files::now();
                for part in wanted.iter().flat_map(|w| &w.parts) {
                    lock(&shared.used).insert(part.sha256, now);
                }
                files::changed(&shared);
                if !trigger.pull() {
                    return;
                }
                let wanted = lock(&shared.wanted);
                if again {
                    drop(
                        shared
                            .changed
                            .wait_timeout_while(wanted, AGAIN, |wanted| !wanted.2),
                    );
                } else {
                    drop(shared.changed.wait_while(wanted, |wanted| !wanted.2));
                }
            }
        });
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        let owner = owner();
        owner.run(store, |_| Ok(()))?;
        let documents = owner.documents(store, |_| Ok(()))?;
        let wanted = wanted(&documents);
        let device = partition(store, &self.shared)?;
        {
            let mut shared = lock(&self.shared.wanted);
            if shared.0 != wanted || shared.1 != device {
                *shared = (wanted.clone(), device, true);
                self.shared.changed.notify_one();
                // What names each file changes now, not once the loader
                // is done: a large model loads for minutes.
                drop(shared);
                files::changed(&self.shared);
            }
        }

        let states = lock(&self.shared.states).clone();
        let mut waiting = Vec::new();
        for model in &wanted {
            let state = states
                .get(&model.name)
                .cloned()
                .unwrap_or_else(|| format!("phase=loading\nsha256={}", to_hex(&model.sha256)));
            if !state.starts_with("phase=loaded") {
                waiting.push(model.name.as_str());
            }
            let spec = inference::model_state_record(&state, &model.name)?;
            let key = Key::of(MODEL_STATE, &model.name);
            match store.get(&key)? {
                None => drop(store.create(key, spec)?),
                Some(published) if published.spec != spec.to_bytes() => {
                    drop(store.update(&key, published.version, spec)?);
                }
                Some(_) => {}
            }
        }
        for published in store.list(&Collection::of(MODEL_STATE))? {
            if !wanted.iter().any(|w| w.name == published.key.id) {
                store.delete(&published.key, published.version)?;
            }
        }
        let why = match waiting.as_slice() {
            [] => String::new(),
            names => format!("not loaded: {}", names.join(", ")),
        };
        inference::NAMESPACE_DESCRIBED.describe(store, &[inference::LOADED])?;
        // Each model's state decides it.
        let models = [::store::Collection::of(MODEL_STATE).every()];
        store.set_condition_from(
            NAMESPACE,
            inference::LOADED.name(),
            waiting.is_empty(),
            &why,
            &models,
        )?;
        Ok(())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The device of the partition labeled `models`, if there is one.
fn partition(store: &mut Client, shared: &Shared) -> Result<Option<String>, Box<dyn Error>> {
    for partition in store.list(&Collection::new(PARTITION_STATE.0, PARTITION_STATE.1))? {
        if let Some(path) = inference::labeled(&partition.spec, LABEL) {
            partition.key.id.clone_into(&mut lock(&shared.partition));
            return Ok(path);
        }
    }
    Ok(None)
}

/// Makes sure the partition at `device` holds each part of `model`'s
/// file: one it hasn't got is fetched from its URL straight onto the
/// partition, checked against its SHA-256 as it comes, and listed only
/// once it matches; room is made for it first by taking off files no
/// document in `wanted` names, used longest ago first, only as many as it
/// needs.
/// `progress` hears which part, of how many, and its bytes so far.
fn ensure(
    shared: &Shared,
    device: &str,
    model: &Wanted,
    wanted: &[Wanted],
    progress: &mut (dyn FnMut(usize, u64, Option<u64>) + Send),
) -> Result<(), String> {
    let at = |err: std::io::Error| format!("{device}: {err}");
    for (n, part) in model.parts.iter().enumerate() {
        let (size, index, room) = {
            let _held = lock(&shared.disk);
            let mut partition = std::fs::File::open(device).map_err(at)?;
            let index = models::read(&mut partition).map_err(at)?;
            if index.find(&part.sha256).is_some() {
                continue;
            }
            let size = partition.seek(SeekFrom::End(0)).map_err(at)?;
            // Its room: what's free, and what cached files hold.
            let named: u64 = index
                .models
                .iter()
                .filter(|m| wanted.iter().any(|w| w.holds(&m.sha256)))
                .map(|m| m.length)
                .sum();
            // Less what files being written have reserved, so a fetch
            // that can't fit fails before it starts.
            let reserved: u64 = lock(&shared.writing)
                .values()
                .map(|(start, end)| end - start)
                .sum();
            (
                size,
                index,
                size.saturating_sub(named + reserved + models::ALIGNMENT),
            )
        };
        let of = if model.parts.len() > 1 {
            format!(" (part {} of {})", n + 1, model.parts.len())
        } else {
            String::new()
        };
        let place = Place {
            device,
            size,
            index: &index,
            wanted,
        };
        let mut done = |done, length| progress(n, done, Some(length));
        // The cluster first: a member that holds the file gives it, and the
        // nodes that want one no member holds wait for the first of them to
        // fetch it from its source.
        let mut said = String::new();
        let found = loop {
            // Out of the draw with no room: it couldn't keep the file.
            let weight = if room == 0 { 0 } else { held::weight() };
            match herd::ask(&part.sha256, weight) {
                herd::Found::Held(length, source) => break Ok((length, source)),
                herd::Found::Absent(why) => break Err(why),
                herd::Found::Coming(why) => {
                    if why != said {
                        println!("inference: waiting for {}{of}: {why}", model.name);
                        said = why;
                    }
                    thread::sleep(HERD);
                }
            }
        };
        let kept = found.and_then(|(length, mut source)| {
            println!("inference: fetching {}{of} from the cluster", model.name);
            place
                .keep(
                    shared,
                    &part.sha256,
                    length,
                    &mut *source,
                    "the cluster",
                    &mut done,
                )
                // A member that gave the wrong file costs this fetch; its
                // source is next.
                .map_err(|why| format!("from the cluster: {why}"))
        });
        let length = match kept {
            Ok(length) => length,
            Err(why) => {
                let url = part.url.as_deref().ok_or_else(|| {
                    format!(
                        "the node hasn't got the file, no member gave it ({why}), and the document gives no url to fetch it from"
                    )
                })?;
                println!("inference: fetching {}{of} from {url}: {why}", model.name);
                let mut body = inference::fetch::open(url, room)?;
                // A server that doesn't say the length is read whole first,
                // to learn it; the rest go straight to the partition as they
                // come.
                let (length, mut source): (u64, Box<dyn Read + Send>) = match body.length {
                    Some(length) => (length, Box::new(body)),
                    None => {
                        let mut bytes = Vec::new();
                        body.read_to_end(&mut bytes)
                            .map_err(|err| format!("fetching from {url}: {err}"))?;
                        (bytes.len() as u64, Box::new(std::io::Cursor::new(bytes)))
                    }
                };
                place.keep(shared, &part.sha256, length, &mut *source, url, &mut done)?
            }
        };
        println!("inference: fetched {}{of} ({length} bytes)", model.name);
        files::changed(shared);
    }
    Ok(())
}

/// Where a fetched file goes: the partition at `device`, of `size` bytes,
/// as its index was last read, keeping the files `wanted` names.
struct Place<'a> {
    device: &'a str,
    size: u64,
    index: &'a models::Index,
    wanted: &'a [Wanted],
}

impl Place<'_> {
    /// Writes the file named `sha256`, `length` bytes from `source`, which
    /// `from` gave, telling `progress` how many are done of how many as
    /// they're written; and lists it once it's whole and its SHA-256 is
    /// `sha256`. Says its length.
    fn keep(
        &self,
        shared: &Shared,
        sha256: &[u8; 32],
        length: u64,
        source: &mut (dyn Read + Send),
        from: &str,
        progress: &mut (dyn FnMut(u64, u64) + Send),
    ) -> Result<u64, String> {
        let at = |err: std::io::Error| format!("{}: {err}", self.device);
        let offset = reserve(
            shared,
            self.device,
            self.size,
            sha256,
            length,
            self.index,
            self.wanted,
        )?;
        let written = write(shared, self.device, offset, length, source, &mut |done| {
            progress(done, length)
        })
        .and_then(|digest| {
            if digest != *sha256 {
                return Err(format!(
                    "{from} gave a file whose SHA-256 is {}, not the document's",
                    to_hex(&digest)
                ));
            }
            let _held = lock(&shared.disk);
            let mut partition = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(self.device)
                .map_err(at)?;
            let model = models::Model {
                sha256: *sha256,
                offset,
                length,
            };
            models::list(&mut partition, model).map_err(at)
        });
        // Whole and listed, or abandoned: either way no longer being
        // written, and its span free unless the index now lists it.
        lock(&shared.writing).remove(sha256);
        written.map(|_| length)
    }
}

/// A place on the partition for a file of `length` bytes named `sha256`,
/// made from cached files if it must, the one used longest ago first, and
/// kept from anyone else until the file is listed or abandoned. `index` is
/// the partition's as last read, used if it can't be read again.
fn reserve(
    shared: &Shared,
    device: &str,
    size: u64,
    sha256: &[u8; 32],
    length: u64,
    index: &models::Index,
    wanted: &[Wanted],
) -> Result<u64, String> {
    let at = |err: std::io::Error| format!("{device}: {err}");
    let _held = lock(&shared.disk);
    let mut partition = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(device)
        .map_err(at)?;
    let mut index = models::read(&mut partition).unwrap_or_else(|_| index.clone());
    let reserved: Vec<(u64, u64)> = lock(&shared.writing).values().copied().collect();
    let used = lock(&shared.used).clone();
    let serving = lock(&shared.serving).clone();
    let verity = lock(&shared.verity).clone();
    let evictable = inference::evictable(&index.models, wanted, &used, &verity);
    // A file a member is reading stays, as a span being written does.
    for cached in evictable
        .into_iter()
        .filter(|cached| !serving.contains_key(&cached.sha256))
    {
        if index.place_beside(length, size, &reserved).is_some() {
            break;
        }
        index = files::remove(shared, &mut partition, &cached.sha256).map_err(at)?;
        lock(&shared.used).remove(&cached.sha256);
        println!(
            "inference: removed {} for room, cached and used longest ago",
            to_hex(&cached.sha256)
        );
    }
    let offset = index
        .place_beside(length, size, &reserved)
        .ok_or("the models partition has no room for the file")?;
    lock(&shared.writing).insert(*sha256, (offset, offset + length));
    Ok(offset)
}

/// Writes the `length` bytes `source` gives to the partition at `offset`
/// as they come, and returns their SHA-256, which trust works out from the
/// same reads. `progress` hears the bytes written so far.
fn write(
    shared: &Shared,
    device: &str,
    offset: u64,
    length: u64,
    source: &mut (dyn Read + Send),
    progress: &mut (dyn FnMut(u64) + Send),
) -> Result<[u8; 32], String> {
    let at = |err: std::io::Error| format!("{device}: {err}");
    let partition = std::fs::OpenOptions::new()
        .write(true)
        .open(device)
        .map_err(at)?;
    let mut writer = Writer {
        source,
        partition,
        shared,
        start: offset,
        at: offset,
        end: offset + length,
        progress,
    };
    let digest = sha256_of(&mut writer)?;
    if writer.at != writer.end {
        return Err(format!(
            "the file ended at {} of its {length} bytes",
            writer.at - offset
        ));
    }
    writer.partition.sync_all().map_err(at)?;
    Ok(digest)
}

/// What reads `source` and writes each read to the partition, at the next
/// place in the span it was given: whoever hashes it also writes it.
struct Writer<'a> {
    source: &'a mut (dyn Read + Send),
    partition: File,
    shared: &'a Shared,
    start: u64,
    at: u64,
    end: u64,
    progress: &'a mut (dyn FnMut(u64) + Send),
}

impl Read for Writer<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.source.read(buf)?;
        if self.at + n as u64 > self.end {
            return Err(std::io::Error::other("the file is longer than it said"));
        }
        if n > 0 {
            let _held = lock(&self.shared.disk);
            self.partition.seek(SeekFrom::Start(self.at))?;
            self.partition.write_all(&buf[..n])?;
        }
        self.at += n as u64;
        (self.progress)(self.at - self.start);
        Ok(n)
    }
}

/// Loads the configured model from the partition, reporting its facts.
fn load(
    shared: &Arc<Shared>,
    device: &str,
    wanted: &Wanted,
) -> Result<(Model, String), Box<dyn Error>> {
    let sha256 = &wanted.sha256;
    // When each stage ended, for one line saying where the time went.
    let started = std::time::Instant::now();
    let mut partition = File::open(device)?;
    let index = models::read(&mut partition)?;
    // Each part's place on the partition.
    let mut parts = Vec::with_capacity(wanted.parts.len());
    for part in &wanted.parts {
        let model = index
            .find(&part.sha256)
            .ok_or("the models partition holds no model with this SHA-256")?;
        parts.push(Stored {
            generation: index.generation,
            offset: model.offset,
            length: model.length,
            sha256: part.sha256,
        });
    }
    // A file checked whole once has a dm-verity tree, and is read through
    // it from then on, every block checked as it's read, so it isn't
    // hashed whole again. One that can't be read so is checked whole, and
    // a new tree made.
    let mapped = match mapped(shared, &index, &parts) {
        Some(Ok(mapped)) => Some(mapped),
        Some(Err(why)) => {
            println!(
                "inference: reading {} through dm-verity failed: {why}; checking it whole",
                to_hex(sha256)
            );
            forget(shared, &parts);
            None
        }
        None => None,
    };
    let loaded = placed(shared, device, wanted, &parts, mapped.as_deref(), started);
    if loaded.is_err() && mapped.is_some() {
        // Read through its tree and still not loaded: checked whole next
        // time, which says if its bytes or its tree are what's wrong.
        forget(shared, &parts);
    }
    let (loaded, facts) = loaded?;
    // The partition's last handle, closed on a thread of its own, timed:
    // the kernel drops a block device's cached pages, here the model's
    // whole file, when its last opener closes it, which shouldn't hold up
    // serving.
    std::thread::spawn(move || {
        let closing = Instant::now();
        drop(partition);
        println!(
            "inference: closing the models partition took {:.1} s",
            closing.elapsed().as_secs_f64()
        );
    });
    Ok((loaded, facts))
}

/// Loads the model in `parts`, from the partition at `device`, or, where
/// `mapped` gives them, from the devices dm-verity reads each through:
/// `(minor, length)` each, in the parts' order.
fn placed(
    shared: &Arc<Shared>,
    device: &str,
    wanted: &Wanted,
    parts: &[Stored],
    mapped: Option<&[(u32, u64)]>,
    started: Instant,
) -> Result<(Model, String), Box<dyn Error>> {
    let sha256 = &wanted.sha256;
    let ranges: Vec<(u64, u64)> = parts
        .iter()
        .map(|part| (part.offset, part.length))
        .collect();
    // Each part's place: its device, and where on it.
    let places: Vec<(String, u64, u64)> = match mapped {
        Some(mapped) => mapped
            .iter()
            .map(|&(minor, length)| (format!("/dev/dm-{minor}"), 0, length))
            .collect(),
        None => ranges
            .iter()
            .map(|&(offset, length)| (device.to_owned(), offset, length))
            .collect(),
    };
    // Each part's bytes checked against its SHA-256 as they stream past,
    // never held whole, on a thread of its own while the model loads: what
    // loads serves nothing until they match, and goes if they don't; and
    // its dm-verity tree made from the same bytes. A part checked this
    // boot, at the same place of the same index, isn't read again. Read
    // through dm-verity, nothing is: every block is checked as it's read.
    let checking = mapped.is_none().then(|| {
        let shared = Arc::clone(shared);
        let device = device.to_owned();
        let parts = parts.to_vec();
        std::thread::spawn(move || check(&shared, &device, &parts))
    });
    let checked = || -> Result<&'static str, Box<dyn Error>> {
        match checking {
            Some(checking) => Ok(checking
                .join()
                .map_err(|_| "checking the model's bytes panicked")??),
            None => Ok("as read, every block, by dm-verity"),
        }
    };
    // The header, over the parts laid back to back.
    let mut readers = Vec::with_capacity(places.len());
    for (on, offset, length) in &places {
        let mut file = File::open(on)?;
        file.seek(SeekFrom::Start(*offset))?;
        readers.push((file.take(*length), *length));
    }
    let header = gguf::read_parts(readers)?;
    let read_header = started.elapsed();
    let length = ranges
        .iter()
        .try_fold(0u64, |sum, (_, n)| sum.checked_add(*n))
        .ok_or("model length overflow")?;
    let architecture = header
        .get("general.architecture")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let (operation, awaits_gpu) = if architecture == "bert" {
        inference::encoder::validate(wanted)?;
        // Encoders perform one independent CPU pass at a time. Check
        // capacity before materializing weights and again for scratch.
        let size = usize::try_from(length)?;
        let room = || available().ok_or("cannot determine memory for the encoder");
        if size > room()? / 2 {
            return Err("insufficient memory for encoder weights".into());
        }
        let bytes = Arc::new(resident(&places, size)?);
        let encoder = inference::encoder::EmbeddingModel::new(&header, bytes, wanted.context)?;
        if encoder.scratch_bytes() > room()? / 2 {
            return Err("insufficient memory for encoder inference".into());
        }
        (Operation::Encode(Box::new(encoder)), false)
    } else {
        place_decoder(&header, wanted, &ranges, &places, mapped, length)?
    };
    // Nothing is served until the bytes are the model's: on a mismatch the
    // backend, the GPU's copy with it, goes as this returns.
    let placed = started.elapsed();
    let checked = checked()?;
    let waited = started.elapsed();
    let (placement, context, sequences) = match &operation {
        Operation::Encode(encoder) => (Placement::Cpu, encoder.context(), 1),
        Operation::Decode(decoder) => {
            let backend = lock(&decoder.backend);
            (backend.placement(), backend.context(), backend.sequences())
        }
    };
    let parameters = header.parameters();
    let mut types: Vec<String> = header
        .tensors
        .iter()
        .map(|t| t.r#type.to_string())
        .collect();
    types.sort();
    types.dedup();
    let mut facts = [
        format!("bytes={length}"),
        format!("architecture={architecture}"),
        format!("parameters={}", parameters.total),
        format!("active-parameters={}", parameters.active),
        format!("types={}", types.join(",")),
        format!("context={context}"),
        format!("placement={}", placement.as_str()),
        format!("conversations={sequences}"),
        format!("checked={checked}"),
        "in-use=0".to_owned(),
    ]
    .join("\n");
    // Advertise the contract of the actual model loaded at this name.
    // A client opening a seat must check its template again after a swap.
    match &operation {
        Operation::Encode(encoder) => {
            facts.push_str(&format!(
                "\noperation=embed\ndimensions={}",
                encoder.dimension()
            ));
        }
        Operation::Decode(decoder) => {
            facts.push_str("\noperation=generate");
            let levels = tokenizer::effort::Effort::levels(decoder.tokenizer.template.as_deref());
            if !levels.is_empty() {
                facts.push_str("\nreasoning-efforts=");
                facts.push_str(&levels.join(","));
            }
        }
    }
    let secs = |d: Duration| d.as_secs_f64();
    println!(
        "inference: {} took {:.1} s: the header {:.1} s, placing it on the {} {:.1} s, waiting for its hash {:.1} s, the rest {:.1} s",
        to_hex(sha256),
        secs(started.elapsed()),
        secs(read_header),
        placement.as_str(),
        secs(placed - read_header),
        secs(waited - placed),
        secs(started.elapsed() - waited),
    );
    let loaded = Model {
        operation,
        placement,
        requested_context: wanted.context,
        awaits_gpu,
        sha256: *sha256,
        parts: parts.to_vec(),
        architecture: architecture.to_owned(),
        seats: Mutex::new(vec![Seated::default(); sequences]),
        freed: std::sync::Condvar::new(),
    };
    drop(header);
    Ok((loaded, facts))
}

fn available() -> Option<usize> {
    std::fs::read_to_string("/proc/meminfo")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"))?
        .trim()
        .strip_suffix("kB")?
        .trim()
        .parse::<usize>()
        .ok()?
        .checked_mul(1024)
}

fn resident(places: &[(String, u64, u64)], size: usize) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size)?;
    for (on, offset, length) in places {
        let mut file = File::open(on)?;
        file.seek(SeekFrom::Start(*offset))?;
        let read = file.take(*length).read_to_end(&mut bytes)?;
        if read as u64 != *length {
            return Err("short read of model weights".into());
        }
    }
    Ok(bytes)
}

fn place_decoder(
    header: &gguf::Header,
    wanted: &Wanted,
    ranges: &[(u64, u64)],
    places: &[(String, u64, u64)],
    mapped: Option<&[(u32, u64)]>,
    length: u64,
) -> Result<(Operation, bool), Box<dyn Error>> {
    let placement = wanted.placement;
    let tokenizer = Tokenizer::new(header)?;
    let mut chat = chat_format(header);
    if let Some(chat) = &mut chat {
        chat.controls(&tokenizer)?;
    }
    if transformer::nemochonk::is(header)
        && !tokenizer::effort::Effort::nano(tokenizer.template.as_deref())
    {
        return Err("unsupported NemoChonk chat template".into());
    }
    // The GPU when its helper serves, else the CPU, which also takes a
    // model the GPU can't run; one placed on either goes there or fails.
    // A model placed on the GPU waits for its helper, which starts with the
    // node, maybe after this: as long as `HELPER` for its socket to appear.
    let helper = Path::new(offload::SOCKET).exists()
        || (placement == Some(Placement::Gpu)
            && platform::syscall::inotify::until(c"/run/node/run/gpu", HELPER, || {
                Path::new(offload::SOCKET).exists().then_some(())
            })
            .is_some());
    if placement == Some(Placement::Gpu) && !helper {
        return Err("its placement is gpu, and the node's GPU helper isn't running".into());
    }
    let gpu = (helper && placement != Some(Placement::Cpu)).then(|| {
        let (socket, sequences) = (Path::new(offload::SOCKET), wanted.conversations as u32);
        let tokens = wanted.context.unwrap_or(0);
        match mapped {
            Some(mapped) => Offloaded::load_mapped(socket, mapped, tokens, sequences),
            None => Offloaded::load(socket, ranges, tokens, sequences),
        }
    });
    let backend = match gpu {
        Some(Ok(offloaded)) => Backend::Gpu(offloaded, Between::default(), 0),
        Some(Err(why)) if placement == Some(Placement::Gpu) => {
            return Err(format!("its placement is gpu, and the GPU can't take it: {why}").into());
        }
        gpu => {
            if let Some(Err(why)) = gpu {
                eprintln!("inference: running on the CPU, not the GPU: {why}");
            }
            // The parts back to back, as the header places its tensors.
            let size = usize::try_from(length)?;
            if transformer::nemochonk::is(header) {
                let layout = transformer::nemochonk::Layout::read(header, size)?;
                let room = available().ok_or("cannot determine memory for Nano")?;
                transformer::context::Cache::nemochonk(&layout).select(
                    wanted.context,
                    layout.context,
                    room.saturating_sub(size) / 2,
                    wanted.conversations,
                )?;
            }
            let bytes = resident(places, size)?;
            // Measure after the weights are resident. Leave half the
            // available memory for scratch buffers and other workloads.
            let available =
                available().ok_or("cannot determine available memory for the CPU context")?;
            let cache = transformer::context::Cache::cpu(header, &bytes)?;
            let tokens = cache.select(
                wanted.context,
                u32::MAX as usize,
                available / 2,
                wanted.conversations,
            )?;
            if transformer::nemochonk::is(header) {
                use transformer::nemochonk::{Cpu, Layout, Model};
                let layout = Layout::read(header, bytes.len())?;
                let mut model = Model::new(layout, Cpu::new(std::io::Cursor::new(bytes)), tokens)?;
                for _ in 1..wanted.conversations {
                    model.add()?;
                }
                Backend::Nano(Box::new(model))
            } else {
                Backend::Cpu(Box::new(
                    Transformer::new(header, bytes, tokens)?.with_sequences(wanted.conversations),
                ))
            }
        }
    };
    let awaits_gpu =
        placement.is_none() && !helper && matches!(backend.placement(), Placement::Cpu);
    let framing = if transformer::nemochonk::is(header) && matches!(backend, Backend::Gpu(..)) {
        prefix::framing(&tokenizer)
    } else {
        None
    };
    let decoder = Decoder {
        framing,
        prefix: Mutex::default(),
        backend: Mutex::new(backend),
        tokenizer,
        chat,
    };
    Ok((Operation::Decode(Box::new(decoder)), awaits_gpu))
}

/// The models, as the gRPC service runs them.
struct Served(Arc<Shared>);

impl Served {
    fn named(&self, name: &str) -> Result<Named, String> {
        // Release models before looking at states, which rated locks first.
        let named = lock(&self.0.models).get(name).cloned();
        named.ok_or_else(|| unloaded(&self.0, name))
    }
}

impl Models for Served {
    fn embed(&self, request: &EmbedRequest, asker: &server::Asker) -> Result<Embedding, String> {
        let name = &request.model;
        let named = self.named(name)?;
        let model = &named.model;
        let Operation::Encode(encoder) = &model.operation else {
            return Err("this model generates tokens and cannot embed text".into());
        };
        let sha256 = to_hex(&model.sha256);
        if request.sha256 != sha256 {
            return Err("the encoder's SHA-256 changed".into());
        }
        // One bounded forward pass, with no queue of texts left behind
        // when a caller gives up. The seat releases on every failure too.
        let seats = lock(&model.seats);
        if seats[0].holder.is_some() {
            return Err("the encoder is busy".into());
        }
        let who = format!("an embedding for {}", asker.requester);
        let _seat = model.occupy(&self.0, name, &who, seats, 0);
        let values = encoder.embed(&request.text)?;
        if !lock(&self.0.models)
            .get(name)
            .is_some_and(|n| Arc::ptr_eq(&n.model, model))
        {
            return Err("the encoder changed during the request".into());
        }
        Ok(Embedding { sha256, values })
    }

    fn generate(
        &self,
        request: &GenerateRequest,
        asker: &server::Asker,
        emit: &mut dyn FnMut(Token) -> bool,
    ) -> Result<(), String> {
        let named = self.named(&request.model)?;
        let decoder = named.model.decoder()?;
        let seat = named.take(
            &self.0,
            &request.model,
            &format!("a generation for {}", asker.requester),
            &mut |why| println!("inference: {why}"),
        );
        let (tokenizer, chat) = (&decoder.tokenizer, &decoder.chat);
        let backend = &mut Engine::new(&seat, decoder);
        let context = backend.context();

        let mut tokens = Vec::new();
        if tokenizer.add_bos {
            tokens.push(tokenizer.bos);
        }
        match (request.chat, chat.as_ref()) {
            // A raw prompt is the caller's, markers and all.
            (false, _) => tokens.extend(tokenizer.encode(&request.prompt)),
            (true, Some(chat)) => tokens.extend(chat.turn(
                tokenizer,
                chat.opening(named.system.as_deref()),
                &request.prompt,
            )),
            (true, None) => {
                return Err(format!(
                    "the node doesn't know {}'s chat format",
                    request.model
                ));
            }
        }
        let prompt = tokens.len();
        if prompt == 0 {
            return Err("the prompt is empty".to_owned());
        }
        if prompt >= context {
            return Err(format!(
                "the prompt takes {prompt} tokens, and the model's context holds {context}"
            ));
        }
        let end = match request.tokens {
            0 => context,
            n => (prompt + n as usize).min(context),
        };
        let mut sampler = Sampler::new(request.temperature, TOP_P, request.seed);
        // The prompt goes through at once; each token after it is the
        // model's, at the position it takes.
        let temperature = sampler.temperature();
        let mut top = backend.top(&tokens, 0, CANDIDATES, temperature)?;
        // In a chat, the turn's own opening, such as `<think>`, is the
        // model's too: shown as its text.
        let chat = chat.as_ref().filter(|_| request.chat);
        if let Some((open, _)) = chat.and_then(|chat| chat.thinking.as_ref())
            && !emit(Token {
                id: 0,
                text: open.clone().into_bytes(),
            })
        {
            rated(&self.0, &request.model, backend.report(&request.model));
            return Ok(());
        }
        for position in prompt..end {
            // From the likeliest, or, when they can't say, from all of
            // them: the same pick either way.
            let next = match sampler.pick(&top.candidates, top.max, top.sum, false) {
                Some(next) => next,
                None => sampler.sample(&backend.logits()?),
            };
            // The end of the text, or of the model's turn.
            let ends = match chat {
                Some(chat) => chat.ends(tokenizer, next),
                None => next == tokenizer.eos || tokenizer.is_control(next),
            };
            if ends {
                break;
            }
            let token = Token {
                id: next,
                text: shown(tokenizer, chat, next),
            };
            let started = Instant::now();
            let open = emit(token);
            backend.emitted(started.elapsed());
            if !open {
                break;
            }
            tokens.push(next);
            if position + 1 < end {
                top = backend.top(&[next], position, CANDIDATES, temperature)?;
            }
        }
        rated(&self.0, &request.model, backend.report(&request.model));
        Ok(())
    }

    /// Holds a conversation in the model's chat format, keeping every
    /// turn's keys and values, so each turn runs only its own tokens.
    fn seat(
        &self,
        model: &str,
        asker: &server::Asker,
        next: &mut dyn FnMut() -> Option<Feed>,
        emit: &mut dyn FnMut(Next) -> bool,
        closed: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        let named = self.named(model)?;
        let decoder = named.model.decoder()?;
        // As any asker: a free place, or a wait, said, until one is.
        let seat = named.take(
            &self.0,
            model,
            &format!("a seat by {}", asker.requester),
            &mut |why| {
                emit(Next {
                    waiting: why,
                    ..Next::default()
                });
            },
        );
        let tokenizer = &decoder.tokenizer;
        let engine = &mut Engine::new(&seat, decoder);
        let context = engine.context();
        let size = tokenizer.len();
        let vocabulary = Vocabulary {
            pieces: (0..size as u32)
                .map(|token| match tokenizer.is_control(token) {
                    true => Vec::new(),
                    false => tokenizer.piece(token),
                })
                .collect(),
            control: (0..size as u32)
                .filter(|&token| tokenizer.is_control(token))
                .collect(),
            end: tokenizer.eos,
            context: context as u32,
            begin: tokenizer.add_bos.then_some(tokenizer.bos),
            template: tokenizer.template.clone(),
            sha256: to_hex(&seat.model.sha256),
            placement: seat.model.placement.as_str().to_owned(),
            prefix: decoder.framing,
        };
        if !emit(Next {
            vocabulary: Some(vocabulary),
            ..Next::default()
        }) {
            return Ok(());
        }
        // What it ran, measured as Generate's and Chat's runs are.
        let fed = fed(engine, &seat, asker, next, emit, closed, &mut |engine| {
            rated(&self.0, model, engine.report(model));
        });
        rated(&self.0, model, engine.report(model));
        fed
    }

    fn chat(
        &self,
        first: Turn,
        asker: &server::Asker,
        next: &mut dyn FnMut() -> Option<String>,
        emit: &mut dyn FnMut(Reply) -> bool,
    ) -> Result<(), String> {
        let model_name = &first.model;
        let named = self.named(model_name)?;
        let decoder = named.model.decoder()?;
        // A chat that waits says so, before any part of its answer.
        let who = format!("a chat by {}", asker.requester);
        let seat = named.take(&self.0, model_name, &who, &mut |why| {
            emit(Reply {
                token: Some(Token {
                    id: 0,
                    text: format!("({why})\n").into_bytes(),
                }),
                end: false,
            });
        });
        let (tokenizer, chat) = (&decoder.tokenizer, &decoder.chat);
        let chat = chat.as_ref().ok_or_else(|| no_chat(&first.model))?;
        let backend = &mut Engine::new(&seat, decoder);
        let context = backend.context();
        let full =
            || format!("the conversation has filled the model's context of {context} tokens");

        let mut sampler = Sampler::new(first.temperature, TOP_P, first.seed);
        let answer = match first.tokens {
            0 => ANSWER,
            n => n as usize,
        };
        let mut tokens = Vec::new();
        if tokenizer.add_bos {
            tokens.push(tokenizer.bos);
        }
        let mut position = 0;
        let mut turn = Some(first.text);
        let mut opening = true;
        while let Some(text) = turn {
            // ChatML's turns are a line apart: the one after the model's
            // end of turn.
            let between = if opening {
                chat.opening(named.system.as_deref())
            } else {
                vec![(chat.between.to_owned(), false)]
            };
            tokens.extend(chat.turn(tokenizer, between, &text));
            if let Some((open, _)) = &chat.thinking
                && !emit(Reply {
                    token: Some(Token {
                        id: 0,
                        text: open.clone().into_bytes(),
                    }),
                    end: false,
                })
            {
                return Ok(());
            }
            opening = false;
            let mut answered = 0;
            loop {
                if tokens.len() >= context {
                    return Err(full());
                }
                // What the model hasn't seen: the turn, or its last token.
                let top = backend.top(
                    &tokens[position..],
                    position,
                    CANDIDATES,
                    sampler.temperature(),
                )?;
                position = tokens.len();
                // An answer at its length ends as the model would end it.
                let next = if answered == answer {
                    tokenizer.eos
                } else {
                    match sampler.pick(&top.candidates, top.max, top.sum, false) {
                        Some(next) => next,
                        None => sampler.sample(&backend.logits()?),
                    }
                };
                answered += 1;
                // The end of the turn stays in the conversation, as the
                // model's chat format has it.
                tokens.push(next);
                if chat.ends(tokenizer, next) {
                    break;
                }
                let token = Token {
                    id: next,
                    text: shown(tokenizer, Some(chat), next),
                };
                let started = Instant::now();
                let open = emit(Reply {
                    token: Some(token),
                    end: false,
                });
                backend.emitted(started.elapsed());
                if !open {
                    return Ok(());
                }
            }
            rated(&self.0, &first.model, backend.report(&first.model));
            if !emit(Reply {
                token: None,
                end: true,
            }) {
                return Ok(());
            }
            turn = next();
        }
        Ok(())
    }
}

/// A seat's feeds, from `next`, run on `engine`, each answered to `emit`,
/// until `next` gives none, `emit` finds the caller gone, or `closed` says
/// it has gone between batches; `measured` publishes what ran each time
/// the caller ends a run.
fn fed(
    engine: &mut Engine<'_>,
    seat: &Seat,
    asker: &server::Asker,
    next: &mut dyn FnMut() -> Option<Feed>,
    emit: &mut dyn FnMut(Next) -> bool,
    closed: &dyn Fn() -> bool,
    measured: &mut dyn FnMut(&mut Engine<'_>),
) -> Result<(), String> {
    let decoder = engine.decoder;
    let tokenizer = &decoder.tokenizer;
    let context = engine.context();
    let size = tokenizer.len();
    // What the seat holds, by position.
    let mut held: Vec<u32> = Vec::new();
    let mut pending = None;
    while let Some(feed) = next() {
        let (position, ids) = match feed.what {
            None => return Err("a feed says what it does".to_owned()),
            Some(What::Open(_)) => return Err("the seat is open already".to_owned()),
            Some(What::Prefix(tokens)) => {
                let fresh = held.is_empty() && pending.is_none() && tokens.position == 0;
                let framed = tokens.ids.len() < context
                    && tokens.ids.iter().all(|&id| (id as usize) < size)
                    && decoder.framing.as_ref().is_some_and(|frame| {
                        frame.accepts(&tokens.ids, |id| tokenizer.is_control(id))
                    });
                let opening = prefix::Opening::new(&seat.name, asker, tokens.ids);
                let offer = lock(&decoder.prefix).offer(opening, fresh, framed, |ids| {
                    engine.run(|backend| match backend {
                        Backend::Gpu(gpu, _, seq) => gpu.restore_prefix(*seq, ids),
                        _ => Ok(false),
                    })
                })?;
                let mut answer = Next::default();
                match offer {
                    prefix::Offer::Ignored => {}
                    prefix::Offer::Capture(opening) => pending = Some(opening),
                    prefix::Offer::Restored(ids) => {
                        held.clone_from(&ids);
                        answer.tokens = ids;
                    }
                }
                if !emit(answer) {
                    return Ok(());
                }
                continue;
            }
            Some(What::Encode(parts)) => {
                let tokens = encoded(tokenizer, &parts.parts);
                if !emit(Next {
                    tokens,
                    ..Next::default()
                }) {
                    return Ok(());
                }
                continue;
            }
            Some(What::Tokens(tokens)) => (tokens.position as usize, tokens.ids),
            Some(What::Text(text)) => (text.position as usize, encoded(tokenizer, &text.parts)),
        };
        if position > held.len() {
            let held = held.len();
            return Err(format!(
                "the seat holds {held} tokens: feed at {held} or before"
            ));
        }
        if position + ids.len() > context {
            return Err(format!(
                "the model's context is {context} tokens: this feed would end at {}",
                position + ids.len()
            ));
        }
        if ids.is_empty() {
            return Err("a feed feeds at least one token".to_owned());
        }
        if let Some(&past) = ids.iter().find(|&&id| id as usize >= size) {
            return Err(format!(
                "the model's vocabulary has {size} tokens: {past} isn't one"
            ));
        }
        let count = match feed.count {
            0 => SEAT_COUNT,
            count => count,
        };
        // A caller that goes back to a prefix the seat keeps and goes on
        // otherwise has ended a run: what it ran is measured then, as a
        // Generate's is at its end. Feeding again what is held there, as
        // to read a step's whole list, ends nothing.
        if held.get(position).is_some_and(|&there| there != ids[0]) {
            measured(engine);
        }
        // A batch at a time, so a seat closed while it feeds stops at
        // the next batch, and gives its place back.
        let mut top = None;
        let boundary = pending
            .as_ref()
            .and_then(|p| p.boundary(position, held.len(), &ids));
        if boundary.is_none() {
            pending = None;
        }
        let (first, rest) = ids.split_at(boundary.unwrap_or(ids.len()).min(ids.len()));
        let mut at = position;
        for part in [first, rest] {
            for chunk in part.chunks(store::client::Seat::BATCH) {
                if closed() {
                    return Ok(());
                }
                top = Some(engine.top(chunk, at, count, feed.temperature)?);
                at += chunk.len();
            }
            if boundary == Some(at - position)
                && let Some(opening) = pending.take()
            {
                lock(&decoder.prefix).capture(opening, |ids| {
                    engine.run(|backend| match backend {
                        Backend::Gpu(gpu, _, seq) => gpu.capture_prefix(*seq, ids),
                        _ => Ok(false),
                    })
                })?;
            }
        }
        held.truncate(position);
        held.extend(&ids);
        let top = top.ok_or("a feed feeds at least one token")?;
        let logits = match feed.all {
            true => engine.logits()?,
            false => Vec::new(),
        };
        let answer = Next {
            tokens: ids,
            candidates: top
                .candidates
                .iter()
                .map(|&(id, logit)| Candidate { id, logit })
                .collect(),
            max: top.max,
            sum: top.sum,
            logits,
            ..Next::default()
        };
        let started = Instant::now();
        let open = emit(answer);
        engine.emitted(started.elapsed());
        if !open {
            return Ok(());
        }
    }
    Ok(())
}

/// How many of the likeliest tokens a seat answers when a feed doesn't
/// say.
const SEAT_COUNT: u32 = 64;

/// Why `name` can't run yet, as its state says: still fetching, with how
/// far it's got; loading; failed, and why; or not named by any Model.
fn unloaded(shared: &Shared, name: &str) -> String {
    let states = lock(&shared.states);
    let Some(state) = states.get(name) else {
        return format!(
            "there's no model {name}: no inference.Model.v1.configuration document names it"
        );
    };
    let value = |key: &str| {
        state
            .lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
    };
    match value("phase") {
        Some("fetching") => {
            let mib = |bytes: Option<&str>| {
                bytes
                    .and_then(|b| b.parse::<u64>().ok())
                    .map_or("?".to_owned(), |b| (b >> 20).to_string())
            };
            format!(
                concat!(
                    "{name} is still downloading: {} of {} MiB; try again when `",
                    env!("CLI"),
                    " get inference.Model.v1.state/{name}` says loaded"
                ),
                mib(value("bytes")),
                mib(value("size")),
                name = name
            )
        }
        Some("loading") => format!(
            concat!(
                "{name} is loading into memory; try again when `",
                env!("CLI"),
                " get inference.Model.v1.state/{name}` says loaded"
            ),
            name = name
        ),
        Some("failed") => format!(
            "{name} failed to load: {}",
            value("reason").unwrap_or("no reason given")
        ),
        _ => format!("{name} isn't loaded yet"),
    }
}

fn main() {
    controller::run(Inference::default(), Path::new(SOCKET))
}

/// The SHA-256 of `bytes`, which trustd works out: this plugin, without
/// privilege, can't use the kernel's.
/// A model's part as the partition stores it: the index's generation,
/// its offset and length, and the SHA-256 its bytes must hash to.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Stored {
    generation: u64,
    offset: u64,
    length: u64,
    sha256: [u8; 32],
}

/// The places whose bytes were checked this boot. A part is written only
/// at a place no index names yet, and a new index has a new generation,
/// so a place checked once holds the same bytes until the node reboots.
static CHECKED: Mutex<std::collections::BTreeSet<Stored>> =
    Mutex::new(std::collections::BTreeSet::new());

/// Checks each of `parts` on the partition at `device` hashes to its
/// SHA-256, unless it was checked at the same place this boot: `now` if any
/// was read, `earlier this boot` if none needed to be. The parts are
/// checked side by side, each on a connection of its own. A part that
/// matches gets a dm-verity tree, made from the very bytes trust hashed,
/// kept on the partition, so from the next load on it's read through
/// dm-verity instead (`mapped`).
fn check(shared: &Arc<Shared>, device: &str, parts: &[Stored]) -> Result<&'static str, String> {
    let unchecked: Vec<Stored> = parts
        .iter()
        .filter(|part| !lock(&CHECKED).contains(part))
        .copied()
        .collect();
    if unchecked.is_empty() {
        return Ok("earlier this boot");
    }
    let checked = std::thread::scope(|scope| {
        let checking: Vec<_> = unchecked
            .iter()
            .map(|part| {
                scope.spawn(move || -> Result<(), String> {
                    let mut partition = File::open(device).map_err(|err| err.to_string())?;
                    partition
                        .seek(SeekFrom::Start(part.offset))
                        .map_err(|err| err.to_string())?;
                    let mut leaves = Leaves::new(partition.take(part.length));
                    let digest = sha256_of(&mut leaves)?;
                    if digest != part.sha256 {
                        return Err(format!(
                            "the model's bytes hash to {}, not its SHA-256",
                            to_hex(&digest)
                        ));
                    }
                    // A tree that can't be kept leaves the file to be
                    // checked whole again next time, no worse than before.
                    if let Err(why) = leaves
                        .tree(device, part)
                        .and_then(|tree| keep_tree(shared, device, part, &tree))
                    {
                        println!(
                            "inference: keeping {}'s dm-verity tree failed: {why}",
                            to_hex(&part.sha256)
                        );
                    }
                    Ok(())
                })
            })
            .collect();
        checking
            .into_iter()
            .map(|check| {
                check
                    .join()
                    .unwrap_or_else(|_| Err("checking a part failed".to_owned()))
            })
            .collect::<Result<Vec<()>, String>>()
    });
    checked?;
    lock(&CHECKED).extend(unchecked);
    Ok("now")
}

/// How many bytes are gathered before their blocks are hashed, side by
/// side, on every core.
const GATHER: usize = 64 << 20;

/// A reader that hashes each 4 KiB block of what passes through it, for
/// the file's dm-verity tree: the very bytes trust hashes, so the root the
/// tree comes to vouches for what the full check passed.
struct Leaves<R> {
    reader: R,
    gathered: Vec<u8>,
    leaves: Vec<[u8; 32]>,
}

impl<R> Leaves<R> {
    fn new(reader: R) -> Leaves<R> {
        Leaves {
            reader,
            gathered: Vec::with_capacity(GATHER),
            leaves: Vec::new(),
        }
    }

    /// Hashes the whole blocks gathered.
    fn hash(&mut self) {
        let whole = self.gathered.len() / controllers::verity::BLOCK * controllers::verity::BLOCK;
        self.leaves.extend(blocks_hashed(&self.gathered[..whole]));
        self.gathered.drain(..whole);
    }

    /// The tree, once every byte has passed: a last part block is read
    /// whole from the partition, as dm-verity reads it.
    fn tree(mut self, device: &str, part: &Stored) -> Result<controllers::verity::Tree, String> {
        let short = (controllers::verity::BLOCK
            - part.length as usize % controllers::verity::BLOCK)
            % controllers::verity::BLOCK;
        if short > 0 {
            let mut tail = vec![0; short];
            let mut partition = File::open(device).map_err(|err| err.to_string())?;
            partition
                .seek(SeekFrom::Start(part.offset + part.length))
                .and_then(|_| partition.read_exact(&mut tail))
                .map_err(|err| format!("reading past the file's end: {err}"))?;
            self.gathered.extend(tail);
        }
        self.hash();
        controllers::verity::tree_of(&self.leaves, protocol::sha256)
    }
}

impl<R: Read> Read for Leaves<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.reader.read(buf)?;
        self.gathered.extend_from_slice(&buf[..n]);
        if self.gathered.len() >= GATHER {
            self.hash();
        }
        Ok(n)
    }
}

/// The SHA-256 of each 4 KiB block of `bytes`, in order, on every core.
fn blocks_hashed(bytes: &[u8]) -> Vec<[u8; 32]> {
    let blocks: Vec<&[u8]> = bytes.chunks(controllers::verity::BLOCK).collect();
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let each = blocks.len().div_ceil(cores).max(1);
    std::thread::scope(|scope| {
        let hashing: Vec<_> = blocks
            .chunks(each)
            .map(|some| scope.spawn(move || some.iter().map(|b| protocol::sha256(b)).collect()))
            .collect();
        hashing
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_else(|_| Vec::<[u8; 32]>::new()))
            .collect()
    })
}

/// Keeps `tree`, of `part`, on the partition at `device`, as a file of its
/// own, named by its SHA-256, and its root in the part's record.
fn keep_tree(
    shared: &Arc<Shared>,
    device: &str,
    part: &Stored,
    tree: &controllers::verity::Tree,
) -> Result<(), String> {
    let at = |err: std::io::Error| format!("{device}: {err}");
    let sha256 = protocol::sha256(&tree.bytes);
    let length = tree.bytes.len() as u64;
    let wanted = lock(&shared.wanted).0.clone();
    let (size, index) = {
        let _held = lock(&shared.disk);
        let mut partition = File::open(device).map_err(at)?;
        let index = models::read(&mut partition).map_err(at)?;
        (partition.seek(SeekFrom::End(0)).map_err(at)?, index)
    };
    if index.find(&sha256).is_none() {
        let offset = reserve(shared, device, size, &sha256, length, &index, &wanted)?;
        let kept = write(
            shared,
            device,
            offset,
            length,
            &mut &tree.bytes[..],
            &mut |_| {},
        )
        .and_then(|digest| {
            if digest != sha256 {
                return Err("the tree's bytes changed as they were written".to_owned());
            }
            let _held = lock(&shared.disk);
            let mut partition = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(device)
                .map_err(at)?;
            models::list(
                &mut partition,
                models::Model {
                    sha256,
                    offset,
                    length,
                },
            )
            .map_err(at)
        });
        lock(&shared.writing).remove(&sha256);
        kept?;
    }
    lock(&shared.verity).insert(
        part.sha256,
        inference::Verity {
            root: tree.root,
            tree: sha256,
        },
    );
    println!(
        "inference: {} checked whole; its dm-verity tree, root {}, is kept as {}, so it's read through dm-verity from now on",
        to_hex(&part.sha256),
        to_hex(&tree.root),
        to_hex(&sha256)
    );
    files::changed(shared);
    Ok(())
}

/// The longest a load waits for the files' kept records to be read back.
const ADOPTION: Duration = Duration::from_secs(60);

/// How long the volume plugin has to map a file.
const MAPPING: Duration = Duration::from_secs(30);

/// Each of `parts` read through dm-verity, as the volume plugin maps it
/// (`storage.Map.v1.action`), if every one has a root on record and its tree on
/// the partition: each device's number and the part's length, in order, or
/// why one couldn't be mapped. `None` if one has no tree.
fn mapped(
    shared: &Shared,
    index: &models::Index,
    parts: &[Stored],
) -> Option<Result<Vec<(u32, u64)>, String>> {
    // The roots the node kept come back with the history, a little after
    // the plugin starts: a load before then would check every file whole.
    {
        let adopted = lock(&shared.adopted);
        let _ = shared
            .adoption
            .wait_timeout_while(adopted, ADOPTION, |adopted| !*adopted);
    }
    let verity = lock(&shared.verity).clone();
    let trees: Vec<(Stored, models::Model, inference::Verity)> = parts
        .iter()
        .map(|part| {
            let kept = *verity.get(&part.sha256)?;
            Some((*part, index.find(&kept.tree)?.clone(), kept))
        })
        .collect::<Option<_>>()?;
    let mut client = match Client::connect(Path::new(SOCKET)) {
        Ok(client) => client,
        Err(err) => return Some(Err(err.to_string())),
    };
    Some(
        trees
            .iter()
            .map(|(part, tree, kept)| {
                map(&mut client, part, tree, kept).map(|minor| (minor, part.length))
            })
            .collect(),
    )
}

/// Asks the volume plugin to map `part`, its tree `tree`, to `kept`'s
/// root, and waits for the device's number.
fn map(
    client: &mut Client,
    part: &Stored,
    tree: &models::Model,
    kept: &inference::Verity,
) -> Result<u32, String> {
    let root = to_hex(&kept.root);
    // Two requests can share a root. The declaration names the result
    // collection and the admission supplies the one ID to follow.
    let binding = client
        .request_binding(&Collection::of("storage.Map.v1.action"))
        .map_err(|err| err.to_string())?;
    let document = format!(
        "api:\n  namespace: storage\n  kind: Map\n  version: v1\n  facet: action\nspec:\n  partition: {LABEL}\n  offset: {}\n  length: {}\n  tree: {}\n  root: \"{root}\"\n",
        part.offset, part.length, tree.offset
    );
    let receipt = match client
        .submit_request(&document, &binding, None)
        .map_err(|err| err.to_string())?
    {
        store::client::Decision::Accepted(accepted) => accepted.receipt,
        store::client::Decision::AwaitingPublication(accepted) => {
            eprintln!("{}", store::client::PENDING);
            accepted.receipt
        }
        store::client::Decision::Refused(verdicts) => {
            let why: Vec<String> = verdicts.into_iter().filter_map(|v| v.rejection).collect();
            return Err(format!("the node refused the mapping: {}", why.join("; ")));
        }
    };
    let until = Instant::now() + MAPPING;
    while Instant::now() < until {
        if let Some((reply, record)) = client
            .read_report(&receipt)
            .map_err(|err| err.to_string())?
            && reply.settled()
            && let Some(mapped) = inference::mapped(&record.spec, &root)
        {
            return mapped;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err("the volume plugin didn't answer in time".to_owned())
}

/// Forgets `parts`' dm-verity trees, so each is checked whole when next
/// loaded, and a new tree made.
fn forget(shared: &Shared, parts: &[Stored]) {
    {
        let mut verity = lock(&shared.verity);
        for part in parts {
            verity.remove(&part.sha256);
        }
    }
    files::changed(shared);
}

fn sha256_of(reader: &mut (impl Read + Send)) -> Result<[u8; 32], String> {
    let started = std::time::Instant::now();
    let mut timed = Timed {
        reader,
        reading: std::time::Duration::ZERO,
        bytes: 0,
    };
    let digest = store::client::Client::connect_waiting(
        store::TRUST_SOCKET,
        std::time::Duration::from_secs(5),
    )
    .map_err(|err| format!("reaching trust: {err}"))?
    .sha256(&mut timed)
    .map_err(|err| err.to_string())?;
    if timed.bytes >= 1 << 30 {
        let gib = timed.bytes as f64 / f64::from(1 << 30);
        println!(
            "inference: {gib:.1} GiB hashed through trust in {:.1} s, {:.1} s of it reading",
            started.elapsed().as_secs_f64(),
            timed.reading.as_secs_f64()
        );
    }
    Ok(digest)
}

/// A reader that counts its bytes and the time spent reading them.
struct Timed<'a, R> {
    reader: &'a mut R,
    reading: std::time::Duration,
    bytes: u64,
}

impl<R: Read> Read for Timed<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let started = std::time::Instant::now();
        let n = self.reader.read(buf)?;
        self.reading += started.elapsed();
        self.bytes += n as u64;
        Ok(n)
    }
}

/// A token's text as a chat shows it: its piece, and for the control
/// token that closes the model's thinking, which has none, that.
fn shown(tokenizer: &Tokenizer, chat: Option<&Chat>, token: u32) -> Vec<u8> {
    if let Some(chat) = chat
        && chat.settings.is_some()
    {
        if chat.opens == Some(token) {
            return b"[THINK]".to_vec();
        }
        if chat.closes == Some(token) {
            return b"[/THINK]".to_vec();
        }
    }
    match chat.and_then(|chat| Some((chat.closes?, chat.thinking.as_ref()?))) {
        Some((closes, (_, close))) if closes == token => close.clone().into_bytes(),
        _ => tokenizer.piece(token),
    }
}
