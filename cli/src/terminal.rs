// SPDX-License-Identifier: MPL-2.0

//! Terminal input, screen updates and progress reports.
//!
//! Raw mode comes from running `stty`, which macOS and Linux both ship, so
//! no `unsafe` code calls the C library. Drawing is plain escape codes on
//! the terminal's alternate screen, which leaves the shell's screen as it
//! was on exit.
//!
//! Reads wait at most a tenth of a second, so the thread reading keys can
//! stand aside while another program, such as an editor, has the terminal.

pub use platform::screen::{Key, Line, fit, keys};

use std::{
    env, fs,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

/// Switches to the alternate screen and hides the cursor.
const ENTER: &str = "\x1b[?1049h\x1b[?25l";
/// Shows the cursor and switches back to the shell's screen.
const LEAVE: &str = "\x1b[?25h\x1b[?1049l";

/// Raw mode, with reads that return after a tenth of a second even when
/// no key came.
const RAW: [&str; 6] = ["raw", "-echo", "min", "0", "time", "1"];

/// The controlling terminal in raw mode, until dropped.
pub struct Terminal {
    tty: File,
    /// The settings `stty -g` gave before raw mode, to restore on drop.
    saved: String,
    /// The last frame drawn, so an unchanged frame isn't sent again.
    shown: String,
    /// Stops the key reader while another program has the terminal.
    gate: Arc<Gate>,
}

impl Terminal {
    pub fn open() -> io::Result<Self> {
        let tty = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
        let saved = stty(&tty, &["-g"])?;
        stty(&tty, &RAW)?;
        let mut terminal = Self {
            tty,
            saved: saved.trim().to_owned(),
            shown: String::new(),
            gate: Arc::default(),
        };
        terminal.tty.write_all(ENTER.as_bytes())?;
        Ok(terminal)
    }

    /// The window's size as (columns, rows).
    pub fn size(&self) -> io::Result<(usize, usize)> {
        let size = stty(&self.tty, &["size"])?;
        let mut numbers = size.split_whitespace().map(str::parse::<usize>);
        match (numbers.next(), numbers.next()) {
            (Some(Ok(rows)), Some(Ok(columns))) => Ok((columns, rows)),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("stty size gave {size:?}"),
            )),
        }
    }

    /// A second handle on the terminal, to read keys from on another thread.
    pub fn input(&self) -> io::Result<Input> {
        Ok(Input {
            tty: self.tty.try_clone()?,
            gate: Arc::clone(&self.gate),
        })
    }

    /// Hands the terminal to `program` with `file` as its argument, as the
    /// shell would, and takes it back when the program ends. The key reader
    /// stands aside meanwhile, so every key goes to the program.
    pub fn hand_over(&mut self, program: &str, file: &Path) -> io::Result<()> {
        self.gate.close();
        self.tty.write_all(LEAVE.as_bytes())?;
        stty(&self.tty, &[&self.saved])?;

        // `sh` finds the program as the shell would, so an editor setting
        // such as `code --wait` works.
        let status = Command::new("sh")
            .arg("-c")
            .arg(format!("{program} \"$1\""))
            .arg("sh")
            .arg(file)
            .stdin(self.tty.try_clone()?)
            .stdout(self.tty.try_clone()?)
            .stderr(self.tty.try_clone()?)
            .status();

        stty(&self.tty, &RAW)?;
        self.tty.write_all(ENTER.as_bytes())?;
        // The program drew over the screen, so the next frame is drawn whole.
        self.shown.clear();
        self.gate.open();

        match status? {
            status if status.success() => Ok(()),
            status => Err(io::Error::other(format!("{program} ended with {status}"))),
        }
    }

    /// Lets the person edit `text` in their editor, `$VISUAL` or `$EDITOR`,
    /// or vi when neither is set, and returns what they saved.
    pub fn edit(&mut self, text: &str, name: &str) -> io::Result<String> {
        let editor = env::var("VISUAL")
            .or_else(|_| env::var("EDITOR"))
            .unwrap_or_else(|_| "vi".to_owned());
        let name = name.replace('/', "-");
        let file = env::temp_dir().join(format!(
            concat!(env!("CLI"), "-{}-{name}"),
            std::process::id(),
            name = name
        ));
        fs::write(&file, text)?;
        let edited = self
            .hand_over(&editor, &file)
            .and_then(|()| fs::read_to_string(&file));
        let _ = fs::remove_file(&file);
        edited
    }

    /// Draws `frame` over the whole window, `columns` wide. Each line is cut
    /// or padded to the width, so nothing from the last frame shows through.
    pub fn draw(&mut self, frame: &[Line], columns: usize) -> io::Result<()> {
        let out = platform::screen::frame(frame, columns);
        if out != self.shown {
            self.tty.write_all(out.as_bytes())?;
            self.tty.flush()?;
            self.shown = out;
        }
        Ok(())
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // Nothing more can be done if these fail: the process is ending.
        let _ = self.tty.write_all(LEAVE.as_bytes());
        let _ = stty(&self.tty, &[&self.saved]);
    }
}

/// The terminal's keys.
pub struct Input {
    tty: File,
    gate: Arc<Gate>,
}

impl Input {
    /// Waits for the next keys pressed. While another program has the terminal, waits for it to end.
    pub fn read(&mut self) -> io::Result<Vec<Key>> {
        let mut bytes = [0; 64];
        loop {
            self.gate.pass();
            // Nothing read means a tenth of a second passed with no key.
            match self.tty.read(&mut bytes)? {
                0 => continue,
                n => return Ok(keys(&bytes[..n])),
            }
        }
    }
}

/// Holds the key reader back between reads while it is closed.
#[derive(Default)]
struct Gate {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    closed: bool,
    /// The reader is waiting at the gate, so it isn't inside a read.
    waiting: bool,
}

impl Gate {
    /// Closes the gate and returns once the reader is waiting at it.
    fn close(&self) {
        let mut state = self.state.lock().expect("no thread panics holding it");
        state.closed = true;
        while !state.waiting {
            state = self
                .changed
                .wait(state)
                .expect("no thread panics holding it");
        }
    }

    fn open(&self) {
        let mut state = self.state.lock().expect("no thread panics holding it");
        state.closed = false;
        self.changed.notify_all();
    }

    /// Called by the reader before each read: waits while the gate is
    /// closed.
    fn pass(&self) {
        let mut state = self.state.lock().expect("no thread panics holding it");
        while state.closed {
            state.waiting = true;
            self.changed.notify_all();
            state = self
                .changed
                .wait(state)
                .expect("no thread panics holding it");
        }
        state.waiting = false;
    }
}

/// Send progress to stderr so a script reading stdout only receives
/// complete lines. The node decides which trial committed. Here we
/// display the steps the client verified for this particular request.
pub fn upgrade_progress() -> impl FnMut(host::upgrade::Step) {
    use host::upgrade::Step;

    const UPGRADE: &str = "boot.Upgrade.v1.action";
    let mut uploading = false;
    move |step| {
        if uploading && !matches!(step, Step::Uploading { .. }) {
            uploading = false;
            eprintln!();
        }
        match step {
            Step::Extension { name, size } => println!("with extension {name} ({size} bytes)"),
            Step::Uploading { sent, size } => {
                uploading = true;
                let mib = |bytes: u64| bytes as f64 / f64::from(1 << 20);
                eprint!(
                    "\ruploading {:.1} of {:.1} MiB ({} %)",
                    mib(sent),
                    mib(size),
                    sent * 100 / size.max(1)
                );
                let _ = io::stderr().flush();
            }
            Step::Staged { .. } => {}
            Step::Asked { id } => println!("asked: {UPGRADE}/{id}"),
            Step::Upgrade {
                phase, step, slot, ..
            } => match (phase.as_str(), step.as_deref(), slot) {
                ("running", Some("rebooting"), Some(slot)) => {
                    println!("slot {slot} selected for trial, waiting for checkpoint and reboot")
                }
                ("running", Some(step), _) => println!("{step}"),
                ("done", _, Some(slot)) => {
                    println!(
                        "slot {slot} committed and the store confirmed recovery of saved records"
                    )
                }
                _ => {}
            },
            Step::Try { slot, phase, why } => match (phase.as_str(), why.is_empty()) {
                ("committed", _) => {}
                ("trying", true) => println!("slot {slot} is on trial"),
                ("trying", false) => {
                    println!("slot {slot} is on trial, waiting on: {}", why.join("; "))
                }
                (phase, true) => println!("slot {slot} {phase}"),
                (phase, false) => println!("slot {slot} {phase}: {}", why.join("; ")),
            },
        }
    }
}

/// A line typed at the terminal without showing it, after `prompt`: a
/// passphrase.
pub fn secret(prompt: &str) -> io::Result<String> {
    let tty = File::options().read(true).write(true).open("/dev/tty")?;
    let mut out = tty.try_clone()?;
    io::Write::write_all(&mut out, prompt.as_bytes())?;
    stty(&tty, &["-echo"])?;
    let mut line = String::new();
    let read = io::BufRead::read_line(&mut io::BufReader::new(tty.try_clone()?), &mut line);
    let restored = stty(&tty, &["echo"]);
    io::Write::write_all(&mut out, b"\n")?;
    read?;
    restored?;
    Ok(line.trim_end_matches(['\r', '\n']).to_owned())
}

/// Ctrl-C at the terminal read as a key while this lives, not as the signal
/// that ends the process, so a command that waits can put back what it did
/// before it ends, as a drill puts the config back. Once it is pressed the
/// terminal is as it was, so a second Ctrl-C ends the command. Without a
/// terminal there is none, and Ctrl-C ends the process as always.
pub struct Interrupt {
    tty: File,
    saved: String,
    pressed: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
}

impl Interrupt {
    /// Starts reading Ctrl-C as a key, if there is a terminal.
    pub fn catch() -> Option<Self> {
        let tty = OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .ok()?;
        let saved = stty(&tty, &["-g"]).ok()?.trim().to_owned();
        // Lines and echo off too, so each key is read as it comes; reads
        // return after a tenth of a second with none.
        stty(
            &tty,
            &["-isig", "-icanon", "-echo", "min", "0", "time", "1"],
        )
        .ok()?;
        let (pressed, done) = (Arc::<AtomicBool>::default(), Arc::<AtomicBool>::default());
        let (mut reader, seen, over) = (
            tty.try_clone().ok()?,
            Arc::clone(&pressed),
            Arc::clone(&done),
        );
        let given = saved.clone();
        std::thread::spawn(move || {
            let mut bytes = [0; 64];
            while !over.load(Ordering::Relaxed) {
                match reader.read(&mut bytes) {
                    Ok(n) if bytes[..n].contains(&0x03) => {
                        seen.store(true, Ordering::Relaxed);
                        // The keys go back as they were, so a second
                        // Ctrl-C ends the command, as always.
                        let _ = stty(&reader, &[&given]);
                        return;
                    }
                    Ok(_) => {}
                    Err(_) => return,
                }
            }
        });
        Some(Self {
            tty,
            saved,
            pressed,
            done,
        })
    }

    /// Whether Ctrl-C was pressed.
    pub fn pressed(&self) -> bool {
        self.pressed.load(Ordering::Relaxed)
    }
}

impl Drop for Interrupt {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        // Nothing more can be done if this fails: the command is ending.
        let _ = stty(&self.tty, &[&self.saved]);
    }
}

/// Runs `stty` on the terminal and returns what it printed.
fn stty(tty: &File, args: &[&str]) -> io::Result<String> {
    let output = Command::new("stty")
        .args(args)
        .stdin(tty.try_clone()?)
        .stderr(Stdio::inherit())
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "stty {} failed: {}",
            args.join(" "),
            output.status
        )));
    }
    String::from_utf8(output.stdout).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_gate_holds_the_reader_until_it_opens() {
        use std::{sync::mpsc, thread, time::Duration};

        let gate = Arc::new(Gate::default());
        let (passed, passes) = mpsc::channel();
        let reader = Arc::clone(&gate);
        thread::spawn(move || {
            loop {
                reader.pass();
                if passed.send(()).is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
        });

        passes.recv().unwrap();
        gate.close();
        // Whatever passed before the gate closed is drained; nothing after.
        while passes.recv_timeout(Duration::from_millis(50)).is_ok() {}
        assert!(passes.recv_timeout(Duration::from_millis(100)).is_err());
        gate.open();
        passes.recv_timeout(Duration::from_secs(1)).unwrap();
    }
}
