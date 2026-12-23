// SPDX-License-Identifier: MPL-2.0

//! `cli model chat <model>`: a conversation with a model the node has
//! loaded. Each line typed is a turn; the model's answer is written as
//! each token comes, and the node keeps the conversation until it ends, at
//! the end of input or `/exit`.

use platform::screen;
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

use crate::endpoint::Endpoint;

/// How long a model's token may take to come, and connecting may take.
pub const TOKEN: Duration = Duration::from_secs(60);

/// How `chat` picks tokens: at a temperature (0 for the likeliest each
/// time), from a seed; and the most an answer takes (0 for the node's
/// own limit).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    pub temperature: f32,
    pub seed: u64,
    pub tokens: u32,
}

/// A seed for a chat that gives none: the clock's nanoseconds, so each
/// chat goes its own way.
pub fn seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos() as u64)
}

/// Waits for the model to be loaded, saying how it goes on
/// one line updated in place: how much is downloaded and how fast, then
/// that it's loading. Fails if it does, with why. Ctrl-C quits.
fn loaded(node: &mut store::client::Client, model: &str) -> Result<(), String> {
    let key = store::Key::of("inference.Model.v1.state", model);
    // The readings in which the count moved, over the last `RATE`, which
    // the rate is worked out across, so a gap between the node's updates
    // can't spike it.
    let mut seen: std::collections::VecDeque<(Instant, u64)> = std::collections::VecDeque::new();
    let mut said = false;
    loop {
        let Some(record) = node.get(&key).map_err(|err| err.to_string())? else {
            // No state at all: the chat itself says why.
            break;
        };
        let read = store::Read::of(&record.spec);
        let field = |key: &str| read.get(key).map(str::to_owned);
        let line = match field("phase").as_deref() {
            Some("failed") => {
                if said {
                    eprintln!();
                }
                return Err(format!(
                    "{model} failed to load: {}",
                    field("reason").unwrap_or_default()
                ));
            }
            Some("fetching") => {
                let number = |key: &str| field(key).and_then(|n| n.parse::<u64>().ok());
                let (bytes, size) = (number("bytes").unwrap_or(0), number("size"));
                let now = Instant::now();
                if seen.back().is_none_or(|(_, before)| *before != bytes) {
                    seen.push_back((now, bytes));
                }
                while seen.len() > 2
                    && seen
                        .front()
                        .is_some_and(|(then, _)| now.duration_since(*then) > RATE)
                {
                    seen.pop_front();
                }
                downloading(model, bytes, size, rate(&seen, now))
            }
            Some("loaded") | None => break,
            Some(_) => format!("{model} loading…"),
        };
        eprint!("\r\x1b[K{line}");
        said = true;
        std::thread::sleep(Duration::from_secs(1));
    }
    if said {
        eprint!("\r\x1b[K");
    }
    Ok(())
}

/// How far back a download's rate is worked out from.
const RATE: Duration = Duration::from_secs(20);

/// Bytes a second across `seen`, the readings in which the count moved,
/// from the first of them to `now`; none until there are two.
fn rate(seen: &std::collections::VecDeque<(Instant, u64)>, now: Instant) -> Option<f64> {
    let (first, start) = seen.front()?;
    let (_, end) = seen.back()?;
    let seconds = now.duration_since(*first).as_secs_f64();
    (seen.len() > 1 && seconds > 0.0).then(|| end.saturating_sub(*start) as f64 / seconds)
}

/// How a download stands, in a line: `qwen3-30b-a3b downloading: 2,654 of
/// 17,697 MiB (15%), 21 MiB/s`.
fn downloading(model: &str, bytes: u64, size: Option<u64>, rate: Option<f64>) -> String {
    let mib = |n: u64| view::grouped(n >> 20);
    let mut line = match size {
        Some(size) if size > 0 => format!(
            "{model} downloading: {} of {} MiB ({}%)",
            mib(bytes),
            mib(size),
            bytes * 100 / size
        ),
        _ => format!("{model} downloading: {} MiB", mib(bytes)),
    };
    if let Some(rate) = rate {
        line.push_str(&format!(", {:.0} MiB/s", rate / f64::from(1 << 20)));
    }
    line
}

/// What a chat is with, said once before it starts: the model, how large
/// it is and where it runs; and how to end.
fn header(node: &mut store::client::Client, model: &str) -> String {
    let state = node
        .get(&store::Key::of("inference.Model.v1.state", model))
        .ok()
        .flatten()
        .map(|record| String::from_utf8_lossy(&record.spec).into_owned())
        .unwrap_or_default();
    let read = store::Read::of(state.as_bytes());
    let field = |key: &'static str| read.get(key);
    let mut about = Vec::new();
    if let Some(parameters) = field("parameters").and_then(|n| n.parse::<f64>().ok()) {
        about.push(
            match field("active-parameters").and_then(|n| n.parse::<f64>().ok()) {
                Some(active) if active < parameters => {
                    format!("{} parameters, {} active", count(parameters), count(active))
                }
                _ => format!("{} parameters", count(parameters)),
            },
        );
    }
    about.push(match field("placement") {
        Some("gpu") => "on the GPU".to_owned(),
        Some("cpu") => "on the CPU, so answers come slowly".to_owned(),
        _ => match field("phase") {
            Some(phase) => format!("{phase}, not loaded yet"),
            None => "not on the node".to_owned(),
        },
    });
    [
        format!("{model} ({})", about.join(", ")),
        "end with Ctrl-D or /exit".to_owned(),
    ]
    .join("\n")
}

/// Chats with `model`, waiting up to `wait` for each token of an answer.
pub fn chat(
    endpoint: &Endpoint,
    model: &str,
    options: &Options,
    wait: Duration,
) -> Result<(), String> {
    let mut node = endpoint
        .connect(Some(TOKEN))
        .map_err(|err| err.to_string())?;
    loaded(&mut node, model)?;
    eprintln!("{}", header(&mut node, model));
    node.set_timeout(Some(wait));
    let mut chat = node
        .chat(model, options.temperature, options.seed, options.tokens)
        .map_err(|err| err.to_string())?;
    let mut out = io::stdout().lock();
    let mut line = String::new();
    loop {
        let _ = write!(out, "> ");
        let _ = out.flush();
        line.clear();
        if io::stdin()
            .read_line(&mut line)
            .map_err(|err| err.to_string())?
            == 0
        {
            let _ = writeln!(out);
            return Ok(());
        }
        let text = line.trim_end_matches(['\n', '\r']);
        if text == "/exit" {
            return Ok(());
        }
        if text.trim().is_empty() {
            continue;
        }
        let mut answered = false;
        // The model's words, as a terminal may be handed them.
        let mut printable = screen::Printable::default();
        // While nothing is being written, a line on a terminal says what
        // it waits on, its dots coming and going, taken off before
        // anything else is written.
        let waiting = Waiting::start(io::IsTerminal::is_terminal(&io::stderr()));
        waiting.show("thinking");
        let said = chat.say(text, |token| {
            if !token.text.is_empty() {
                waiting.hide();
            }
            answered |= !token.text.is_empty();
            let _ = out.write_all(&printable.pass(&token.text));
            let _ = out.flush();
        });
        waiting.hide();
        let _ = out.write_all(printable.finish());
        // An error starts its own line, after any answer cut short.
        if let Err(err) = said {
            if answered {
                let _ = writeln!(out);
            }
            return Err(err.to_string());
        }
        let _ = writeln!(out, "\n");
    }
}

/// A line on a terminal saying what a chat waits on, `thinking.`,
/// `thinking..`, `thinking...` in turn, drawn by a thread of its own;
/// nothing where standard error isn't a terminal.
struct Waiting {
    shown: std::sync::Arc<std::sync::Mutex<Option<&'static str>>>,
    on: bool,
}

impl Waiting {
    /// How often its dots change.
    const TICK: Duration = Duration::from_millis(400);

    fn start(on: bool) -> Waiting {
        let shown = std::sync::Arc::new(std::sync::Mutex::new(None::<&'static str>));
        if on {
            let drawing = std::sync::Arc::downgrade(&shown);
            std::thread::spawn(move || {
                let mut dots = 0;
                // Until the chat's turn is over and it goes.
                while let Some(shown) = drawing.upgrade() {
                    if let Some(label) = *shown.lock().unwrap_or_else(|e| e.into_inner()) {
                        dots = dots % 3 + 1;
                        eprint!("\r\x1b[2m     {label}{}\x1b[0m\x1b[K", ".".repeat(dots));
                    }
                    drop(shown);
                    std::thread::sleep(Self::TICK);
                }
            });
        }
        Waiting { shown, on }
    }

    /// Shows `label`, until it's hidden.
    fn show(&self, label: &'static str) {
        if self.on {
            *self.shown.lock().unwrap_or_else(|e| e.into_inner()) = Some(label);
        }
    }

    /// Takes the line off, if it's there.
    fn hide(&self) {
        let mut shown = self.shown.lock().unwrap_or_else(|e| e.into_inner());
        if shown.take().is_some() {
            eprint!("\r\x1b[K");
        }
    }
}

/// A count of parameters as models are named: `35B`, `3.3B`, `135M`.
fn count(n: f64) -> String {
    let (n, unit) = if n >= 1e9 {
        (n / 1e9, "B")
    } else {
        (n / 1e6, "M")
    };
    let text = format!("{n:.1}");
    format!("{}{unit}", text.strip_suffix(".0").unwrap_or(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_reads_as_how_far_and_how_fast() {
        assert_eq!(
            downloading(
                "qwen3-30b-a3b",
                2654 << 20,
                Some(17697 << 20),
                Some(21.0 * f64::from(1 << 20))
            ),
            "qwen3-30b-a3b downloading: 2,654 of 17,697 MiB (14%), 21 MiB/s"
        );
        assert_eq!(
            downloading("m", 5 << 20, None, None),
            "m downloading: 5 MiB"
        );
    }

    #[test]
    fn the_rate_is_steady_across_a_gap_in_updates() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        // 10 MiB/s, updated only every 10 s: no spike when one lands.
        let seen: std::collections::VecDeque<(Instant, u64)> =
            [(at(0), 0), (at(10), 100 << 20), (at(20), 200 << 20)]
                .into_iter()
                .collect();
        let mib = rate(&seen, at(20)).unwrap() / f64::from(1 << 20);
        assert!((mib - 10.0).abs() < 0.01, "{mib}");
        // One reading is no rate.
        let one: std::collections::VecDeque<(Instant, u64)> = [(start, 5)].into_iter().collect();
        assert_eq!(rate(&one, start), None);
    }
}
