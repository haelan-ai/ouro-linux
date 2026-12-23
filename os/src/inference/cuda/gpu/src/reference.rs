// SPDX-License-Identifier: MPL-2.0

//! One model, one sequence, on the same authenticated socket as the
//! production helper. Built only for the isolated Spark comparison.

mod listener;

use offload::{Loaded, Request};
use std::{
    ffi::c_void,
    fs::File,
    io,
    os::{fd::AsRawFd, unix::net::UnixStream},
    ptr::NonNull,
};

const MODEL: &str = "6398189eea830e886267e26ca5728694b02c4c1bbf144b34b8fd966fd4eea093";
const LENGTH: u64 = 55_182_846_784;
const BATCH: usize = 64;
const RESERVE: usize = 8 << 30;

fn room(gpu: &cuda::Context, extra: usize) -> Result<(), String> {
    // Match the production helper's accounting on integrated GPUs. Raw
    // CUDA free memory excludes pages the kernel can reclaim without swap.
    let (available, _) = gpu.memory().map_err(|e| e.to_string())?;
    println!("gpu: {available} available bytes, {extra} requested, {RESERVE} reserved");
    match available.checked_sub(extra) {
        Some(left) if left >= RESERVE => Ok(()),
        _ => Err("insufficient GPU memory for Nano and its reserve".into()),
    }
}

#[link(name = "reference")]
unsafe extern "C" {
    fn reference_open(
        fd: i32,
        base: i64,
        bytes: i64,
        context: u32,
        vocabulary: *mut u32,
    ) -> *mut c_void;
    fn reference_close(engine: *mut c_void);
    fn reference_trim(engine: *mut c_void, keep: i32) -> bool;
    fn reference_feed(engine: *mut c_void, ids: *const u32, count: i32) -> *const f32;
}

struct Engine {
    handle: NonNull<c_void>,
    _partition: File,
    loaded: Loaded,
    held: Vec<u32>,
    last: Vec<f32>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        // This connection owns the only handle, and still holds the file.
        unsafe { reference_close(self.handle.as_ptr()) };
    }
}

impl Engine {
    fn open(request: Request, gpu: &cuda::Context) -> Result<Self, String> {
        let Request::Load {
            parts,
            context,
            sequences: 1,
        } = request
        else {
            return Err("benchmark requires one local conversation".into());
        };
        if !(2..=25_312).contains(&context) {
            return Err("benchmark requires an explicit context of 2 through 25312".into());
        }
        let mut file = File::open("/dev/disk/by-partlabel/models").map_err(|e| e.to_string())?;
        let index = models::read(&mut file).map_err(|e| e.to_string())?;
        let mut digest = [0_u8; 32];
        for (i, byte) in digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&MODEL[2 * i..2 * i + 2], 16).map_err(|e| e.to_string())?;
        }
        let m = index.find(&digest).ok_or("pinned Nano file missing")?;
        if parts != [(m.offset, LENGTH)]
            || m.length != LENGTH
            || m.offset > i64::MAX as u64 - LENGTH
        {
            return Err("expected precisely the indexed Nano extent".into());
        }
        room(gpu, LENGTH as usize)?;
        let mut vocabulary = 0;
        // The adapter reads only this extent. It borrows the descriptor,
        // initializes vocabulary before success and returns an owned handle.
        let handle = NonNull::new(unsafe {
            reference_open(
                file.as_raw_fd(),
                m.offset as i64,
                LENGTH as i64,
                context,
                &mut vocabulary,
            )
        })
        .ok_or("llama.cpp CUDA failed to construct the model or context")?;
        let engine = Self {
            handle,
            _partition: file,
            loaded: Loaded {
                vocabulary,
                context,
                sequences: 1,
                batch: BATCH as u32,
                bytes_per_sequence: 0,
            },
            held: Vec::new(),
            last: Vec::new(),
        };
        if !(1..=1_000_000).contains(&vocabulary) {
            return Err("invalid reference vocabulary".into());
        }
        room(gpu, 0)?;
        Ok(engine)
    }

    fn feed(&mut self, position: u32, ids: &[u32]) -> Result<&[f32], String> {
        let at = position as usize;
        if at > self.held.len()
            || ids.is_empty()
            || ids.len() > BATCH
            || at + ids.len() > self.loaded.context as usize
            || ids.iter().any(|&id| id >= self.loaded.vocabulary)
        {
            return Err("invalid benchmark feed".into());
        }
        let handle = self.handle.as_ptr();
        // The handle is live and exclusively borrowed. Both position and
        // batch length fit i32. A refused partial trim requires cold replay.
        if at < self.held.len() && !unsafe { reference_trim(handle, at as i32) } {
            if at == 0 || !unsafe { reference_trim(handle, 0) } {
                return Err("could not clear reference state".into());
            }
            for chunk in self.held[..at].chunks(BATCH) {
                if unsafe { reference_feed(handle, chunk.as_ptr(), chunk.len() as i32) }.is_null() {
                    return Err("reference prefix replay failed".into());
                }
            }
        }
        let logits = unsafe { reference_feed(handle, ids.as_ptr(), ids.len() as i32) };
        if logits.is_null() {
            return Err("reference feed failed".into());
        }
        // The last prediction has one initialized f32 per vocabulary
        // entry. Copy before any other call can invalidate that view.
        let scores = unsafe { std::slice::from_raw_parts(logits, self.loaded.vocabulary as usize) };
        if scores.iter().any(|v| !v.is_finite()) {
            return Err("nonfinite reference logits".into());
        }
        self.held.truncate(at);
        self.held.extend_from_slice(ids);
        self.last.clear();
        self.last.extend_from_slice(scores);
        Ok(&self.last)
    }

    fn request(&mut self, request: Request) -> Result<Vec<u8>, String> {
        let (position, ids, top, temperature) = match request {
            Request::Forward {
                sequence: 0,
                position,
                token,
                top,
                temperature,
            } => (position, vec![token], top, temperature),
            Request::Prefill {
                sequence: 0,
                start,
                tokens,
                top,
                temperature,
            } => (start, tokens, top, temperature),
            Request::Logits { sequence: 0 } if !self.last.is_empty() => {
                return Ok(bytes(&self.last));
            }
            Request::Step { tokens } if tokens.len() == 1 && tokens[0].sequence == 0 => {
                let entry = tokens[0];
                let logits = self.feed(entry.position, &[entry.token])?;
                return Ok(offload::steps(&[offload::select(
                    logits,
                    entry.top.max(1) as usize,
                    entry.temperature,
                )]));
            }
            Request::Sequences { count: 1 } => return Ok(self.loaded.encode()),
            Request::Capture { sequence: 0, .. } | Request::Restore { sequence: 0, .. } => {
                return Ok(vec![0]);
            }
            _ => return Err("unsupported benchmark request".into()),
        };
        let logits = self.feed(position, &ids)?;
        Ok(if top == 0 {
            bytes(logits)
        } else {
            offload::select(logits, top as usize, temperature).encode()
        })
    }
}

fn bytes(logits: &[f32]) -> Vec<u8> {
    logits.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn serve(mut stream: UnixStream, gpu: &cuda::Context) -> io::Result<()> {
    let mut engine: Option<Engine> = None;
    while let Some(message) = offload::receive(&mut stream)? {
        let answer = match (Request::decode(&message), engine.as_mut()) {
            (Some(request), None) => Engine::open(request, gpu).map(|loaded| {
                let reply = loaded.loaded.encode();
                engine = Some(loaded);
                reply
            }),
            (Some(request), Some(loaded)) => loaded.request(request),
            (None, _) => Err("invalid benchmark message".into()),
        };
        offload::send(&mut stream, &offload::answer(&answer))?;
        // A failed decode can leave a partial cache. Destroy the context.
        if let Err(why) = answer {
            return Err(io::Error::other(why));
        }
    }
    Ok(())
}

fn main() {
    let gpu = cuda::Context::new(0).expect("opening the GPU for the reference");
    println!("gpu: benchmark only, llama.cpp 1d113fe CUDA, one sequence, F32 cache");
    listener::listen(|stream| {
        if let Err(e) = serve(stream, &gpu) {
            eprintln!("gpu: benchmark connection: {e}");
        }
    });
}
