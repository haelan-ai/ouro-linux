// SPDX-License-Identifier: MPL-2.0

//! A signed live check. Only the identity and measurements go through the
//! store. The trace lives in this worker until the comparison ends.

use super::{Backend, Engine, Model, Seat, Shared, held::Serving, lock, sha256_of};
use inference::{
    hex, to_hex,
    verification::{self, ANSWER, Fields, measurements},
};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
use store::{Event, Key, Record, SOCKET, client::Client};
use transformer::{
    fidelity::{self, CONTEXT, PROMPTS, Parts, Result, Verdict, bundle, suite},
    hybrid::{self, Hybrid, Storage},
    nemochonk,
};

pub(super) fn run(shared: &Arc<Shared>) -> ! {
    loop {
        if let Err(e) = serve(shared) {
            eprintln!("inference: verification connection: {e}");
        }
        thread::sleep(Duration::from_secs(1));
    }
}

// A second check gets an immediate refusal while the worker is occupied.
// Keep claims and all updates on the original writer connection.
fn serve(shared: &Arc<Shared>) -> Result {
    let socket = Path::new(SOCKET);
    let mut writer = Client::connect(socket)?;
    let requests = verification::claim(&mut writer)?;
    let writer = Arc::new(Mutex::new(writer));
    let mut watch = Client::connect(socket)?.watch(&requests)?;
    let mut worker: Option<thread::JoinHandle<()>> = None;
    loop {
        let event = watch.next_event()?;
        let pending = match event {
            Event::Created(request) => vec![request],
            Event::Snapshot(requests) => requests,
            _ => continue,
        };
        for request in pending {
            let key = Key::of(ANSWER.r#type(), &request.key.id);
            if lock(&writer).get(&key)?.is_some() {
                continue;
            }
            let read = store::Read::of(&request.spec);
            let requester = read.get("requester").unwrap_or("unknown").to_owned();
            let source = request.key.to_string();
            if worker.as_ref().is_some_and(|w| !w.is_finished()) {
                lock(&writer).create(
                    key,
                    ANSWER.write_failed("another verification is running", &requester, &source),
                )?;
                continue;
            }
            let record = lock(&writer).create(
                key,
                ANSWER.write_answer("running", &[], &requester, &source),
            )?;
            let mut job = Job {
                writer: Arc::clone(&writer),
                record,
                source,
                requester,
                identity: vec![],
            };
            let shared = Arc::clone(shared);
            worker = Some(thread::spawn(move || {
                let result = verify(&shared, &read, &mut job);
                let update = match result {
                    Ok(fields) => job.publish("done", fields),
                    Err(e) => job.publish(
                        "failed",
                        vec![(config::field!(ANSWER, "reason"), e.to_string())],
                    ),
                };
                if let Err(e) = update {
                    eprintln!("inference: reporting {}: {e}", job.source);
                }
            }));
        }
    }
}

struct Job {
    writer: Arc<Mutex<Client>>,
    record: Record,
    source: String,
    requester: String,
    identity: Fields,
}

impl Job {
    fn publish(&mut self, phase: &str, mut fields: Fields) -> Result {
        fields.extend_from_slice(&self.identity);
        let answer = ANSWER.write_answer(phase, &fields, &self.requester, &self.source);
        self.record = lock(&self.writer).update(&self.record.key, self.record.version, answer)?;
        Ok(())
    }

    fn progress(&mut self, activity: &str, mut fields: Fields) -> Result {
        fields.push((config::field!(ANSWER, "activity"), activity.to_owned()));
        self.publish("running", fields)
    }
}

struct Gpu<'a> {
    engine: Engine<'a>,
    nano: bool,
}

impl fidelity::Engine for Gpu<'_> {
    fn prompt(
        &mut self,
        tokens: &[u32],
        observe: &mut dyn FnMut(usize, &[f32]),
    ) -> Result<Vec<f32>> {
        if !self.nano {
            return fidelity::sequential_prompt(self, tokens, observe);
        }
        // Submit the opening once through the same batched call used by
        // the operator. Discard its candidate and read every raw score.
        self.engine.top(tokens, 0, 1, 0.)?;
        Ok(self.engine.logits()?)
    }

    fn step(
        &mut self,
        token: u32,
        position: usize,
        _: &mut dyn FnMut(usize, &[f32]),
    ) -> Result<Vec<f32>> {
        let position = u32::try_from(position)?;
        self.engine.run(|b| match b {
            Backend::Gpu(device, _, sequence) => Ok(device.forward(*sequence, token, position)?),
            _ => Err("verification requires CUDA".into()),
        })
    }
}

fn reserve(shared: &Arc<Shared>, name: &str, model: &Arc<Model>) -> Result<Seat> {
    let seats = lock(&model.seats);
    let sequence = seats
        .iter()
        .position(|s| s.holder.is_none())
        .ok_or("no idle GPU conversation")?;
    Ok(model.occupy(shared, name, "inference verification", seats, sequence))
}

fn verify(shared: &Arc<Shared>, read: &store::Read, job: &mut Job) -> Result<Fields> {
    let name = read.get("model").ok_or("missing model")?;
    let url = read.get("trace").ok_or("missing trace URL")?;
    let digest = read
        .get("sha256")
        .and_then(hex)
        .ok_or("missing trace SHA-256")?;
    let model = lock(&shared.models)
        .get(name)
        .map(|n| Arc::clone(&n.model))
        .ok_or("model isn't loaded")?;
    let same = || {
        lock(&shared.models)
            .get(name)
            .is_some_and(|n| Arc::ptr_eq(&n.model, &model))
    };
    if !matches!(
        model.architecture.as_str(),
        hybrid::ARCHITECTURE | nemochonk::ARCHITECTURE
    ) {
        return Err("verification requires Qwen4 or Nano".into());
    }
    let decoder = model.decoder()?;
    if !matches!(*lock(&decoder.backend), Backend::Gpu(..)) {
        return Err("verification requires a GPU placement".into());
    }
    let pins: Vec<_> = model.parts.iter().map(|p| to_hex(&p.sha256)).collect();
    job.identity
        .push((config::field!(ANSWER, "model"), name.to_owned()));
    job.identity
        .push((config::field!(ANSWER, "sha256"), to_hex(&digest)));
    for pin in &pins {
        job.identity
            .push((config::field!(ANSWER, "parts"), pin.clone()));
    }
    job.progress("fetching reference", vec![])?;
    let mut bytes = Vec::new();
    controllers::fetch::direct(url, bundle::LIMIT as u64)?.read_to_end(&mut bytes)?;
    if sha256_of(&mut bytes.as_slice())? != digest {
        return Err("reference SHA-256 mismatch".into());
    }
    let frames = bundle::decode(&bytes, &pins.iter().map(String::as_str).collect::<Vec<_>>())?;
    job.progress("checking model files", vec![])?;
    // Reserve reads under the same lock as eviction. No partition or
    // conversation lock spans hashing, loading or CPU computation.
    let device = lock(&shared.wanted)
        .1
        .clone()
        .ok_or("no models partition")?;
    let _readers = {
        let _disk = lock(&shared.disk);
        let index = models::read(&mut File::open(&device)?)?;
        let mut readers = Vec::new();
        for p in &model.parts {
            let file = index
                .find(&p.sha256)
                .ok_or("model part no longer present")?;
            if (file.offset, file.length) != (p.offset, p.length) {
                return Err("model part moved".into());
            }
            readers.push(Serving::start(shared, p.sha256));
        }
        readers
    };
    let mut extents = Vec::new();
    for p in &model.parts {
        let mut file = File::open(&device)?;
        file.seek(SeekFrom::Start(p.offset))?;
        if sha256_of(&mut (&file).take(p.length))? != p.sha256 {
            return Err("model part digest mismatch".into());
        }
        extents.push((file, p.offset, p.length));
    }
    let (header, parts) = Parts::extents(extents)?;
    let vocabulary = &decoder.tokenizer;
    let (nano, mut shape) = match model.architecture.as_str() {
        nemochonk::ARCHITECTURE if nemochonk::is(&header) => {
            let layout = nemochonk::Layout::read(&header, parts.length)?;
            let shape = fidelity::Shape::nano(&layout, vocabulary.len())?;
            (Some(layout), shape)
        }
        hybrid::ARCHITECTURE if hybrid::is(&header) => {
            let weights =
                hybrid::Weights::read(&header, parts.length, CONTEXT, &mut |r| parts.read(r))?;
            (None, fidelity::Shape::hybrid(&weights, vocabulary.len())?)
        }
        _ => return Err("loaded architecture and model files differ".into()),
    };
    let seat = reserve(shared, name, &model)?;
    let mut gpu = Gpu {
        engine: Engine::new(&seat, decoder),
        nano: nano.is_some(),
    };
    shape.context = shape.context.min(gpu.engine.context());
    let encode = |prompt: &str| {
        let mut ids = Vec::new();
        if vocabulary.add_bos {
            ids.push(vocabulary.bos);
        }
        ids.extend(vocabulary.encode_plain(prompt));
        ids
    };
    let progress = |s: &suite::Suite, i: usize, backend: &str| -> Result {
        if !same() {
            return Err("loaded model changed".into());
        }
        job.progress(
            &format!("{backend} prompt {i}/{}", PROMPTS.len()),
            measurements(s),
        )
    };
    let suite = if let Some(layout) = nano {
        suite::run(
            frames,
            shape,
            encode,
            || Ok(nemochonk::Decoder::new(layout.clone(), parts.nano_cpu(1)?)),
            &mut gpu,
            progress,
        )?
    } else {
        suite::run(
            frames,
            shape,
            encode,
            || {
                Ok(Hybrid::load(
                    &header,
                    parts.length,
                    CONTEXT,
                    parts.clone(),
                    1,
                )?)
            },
            &mut gpu,
            progress,
        )?
    };
    let verdict = match suite.verdict(same()) {
        Verdict::Agree => "agree",
        Verdict::NearTie => "near-tie",
        Verdict::Reject => return Err("incomplete comparison or loaded model changed".into()),
    };
    let mut fields = measurements(&suite);
    fields.push((config::field!(ANSWER, "verdict"), verdict.into()));
    Ok(fields)
}
