// SPDX-License-Identifier: MPL-2.0

//! The node's console: the console `ouro console` shows too
//! (`view::Console`), on the node's own terminal, redrawn in place.
//!
//! 1. **Node**: what the node is and how it's doing, from the store: its
//!    name, the slot it booted, Secure Boot and the image's measured hash,
//!    whether it's ready and every condition, its addresses, route and name
//!    servers, the clock, its disks and programs, and where the API is.
//! 2. **Records**: the store to browse, read-only. Anyone at the console
//!    sees it, so it reads holding `read` alone, and the store masks what's
//!    sensitive.
//! 3. **Logs**: every program's lines from the journal, newest at the
//!    bottom, which ←→ narrow to one program.
//! 4. **Kernel**: the kernel's own messages, which init journals as the
//!    program `dmesg`.
//!
//! What only the node's console has is break-glass recovery: R opens it
//! (see `recovery`). 1 to 4, Tab or F1–F4 switch tabs; ↑↓, PgUp and PgDn
//! scroll, and End goes back to following the newest line. init starts it
//! on the console unless the kernel command line says `ouro.node.console=plain`,
//! and then the console is lines, as before. With the screen up, the kernel
//! puts only emergencies on the console, so its messages don't scribble
//! over it; they are all on the Kernel tab.

mod recovery;

use std::{
    io::{self, Read, Write},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};

use screen::{Line, Style};
use store::{Event, SOCKET, client::Client};
use view::{Console, Level, Tab, console::KEPT};

/// The fewest milliseconds between redraws.
const FRAME: Duration = Duration::from_millis(100);
/// How often to ask the terminal its size, which a serial line can't
/// announce.
const MEASURE: Duration = Duration::from_secs(5);
/// How long to wait before watching the store again after a watch ends.
const RETRY: Duration = Duration::from_secs(1);
/// The node's console's tabs.
/// By use, the first four as they were before the tabs the schemas name
/// (`Marked`) came.
const TABS: [Tab; 6] = [
    Tab::Node,
    Tab::Records,
    Tab::Logs,
    Tab::Kernel,
    Tab::Marked,
    Tab::Focus,
];

/// What reaches the console's loop.
enum Message {
    Event(Event),
    Log(journal::Entry),
    Key(screen::Key),
    Size(u16, u16),
}

/// The console, its window's size and break-glass recovery.
struct Screen {
    console: Console,
    rows: u16,
    columns: u16,
    recovery: recovery::Recovery,
}

fn main() {
    let mut out = io::stdout();
    let input = io::stdin();
    let raw = syscall::terminal::Raw::enter(&input);
    if let Err(err) = &raw {
        println!("console: the console isn't a terminal ({err}), so there's no screen to draw");
        loop {
            thread::park();
        }
    }
    // The kernel's messages go to the Kernel tab; on the console, only
    // emergencies, which init set before starting this program.

    let (sender, messages) = mpsc::channel();
    watch(sender.clone());
    follow_logs(sender.clone());
    read_keys(sender.clone());

    let (rows, columns) = syscall::terminal::size(&out).unwrap_or((24, 80));
    let mut screen = Screen {
        console: Console::new(&TABS, Tab::Node, Level::Store),
        rows,
        columns,
        recovery: recovery::Recovery::Off,
    };
    // The alternate screen, without a cursor.
    let _ = out.write_all(b"\x1b[?1049h\x1b[?25l");
    run(&mut screen, &messages, &mut out);
}

/// Takes messages and redraws, at most once a frame, until the inputs are
/// gone, which they never are.
fn run(screen: &mut Screen, messages: &Receiver<Message>, out: &mut impl Write) {
    let mut measured = Instant::now() - MEASURE;
    let mut drawn = Instant::now() - FRAME;
    let mut dirty = true;
    loop {
        if measured.elapsed() >= MEASURE {
            measured = Instant::now();
            let _ = out.write_all(screen::ASK_SIZE);
            let _ = out.flush();
        }
        match messages.recv_timeout(FRAME) {
            Ok(message) => {
                screen.take(message);
                dirty = true;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if dirty && drawn.elapsed() >= FRAME {
            let lines = screen.lines();
            let _ = out.write_all(screen::frame(&lines, usize::from(screen.columns)).as_bytes());
            let _ = out.flush();
            drawn = Instant::now();
            dirty = false;
        }
    }
}

impl Screen {
    fn take(&mut self, message: Message) {
        match message {
            Message::Event(event) => self.console.apply(event, Instant::now()),
            Message::Log(entry) => self.console.log(entry),
            Message::Size(rows, columns) => (self.rows, self.columns) = (rows, columns),
            Message::Key(key) if self.recovery.is_on() => self.recovery.press(key),
            // R is recovery's, but while a search is typed, where it's
            // text.
            Message::Key(screen::Key::Char('r' | 'R')) if !self.console.typing() => {
                self.recovery.start()
            }
            Message::Key(key) => {
                let half = usize::from(self.rows / 2).max(1);
                self.console.press(key, half);
            }
        }
    }

    /// Everything on the screen, top to bottom: recovery while it's open,
    /// else the console.
    fn lines(&self) -> Vec<Line> {
        let rows = usize::from(self.rows);
        let columns = usize::from(self.columns);
        if self.recovery.is_on() {
            let body = rows.saturating_sub(2);
            let mut lines = self.recovery.lines(body);
            lines.truncate(body);
            lines.resize(body, Line::default());
            lines.push(Line::default());
            lines.push(Line::of(Style::Warn, &format!(" {}", self.recovery.keys())));
            return lines;
        }
        let mut keys = self.console.moves();
        keys.push("R recovery".to_owned());
        keys.push("Ctrl-Alt-Del reboots".to_owned());
        self.console.lines(
            columns,
            rows,
            Instant::now(),
            self.console.title(),
            Line::of(Style::Dim, &keys.join("  ")),
        )
    }
}

/// Watches the whole store, again whenever a watch ends.
fn watch(sender: Sender<Message>) {
    thread::spawn(move || {
        loop {
            // Read-only: anyone at the console sees what it reads, so it
            // holds `read` alone, and the store masks what's sensitive.
            let watched = Client::connect(SOCKET).and_then(|mut client| {
                client.set_permissions(&["r"]);
                client.watch_all()
            });
            if let Ok(mut watch) = watched {
                while let Ok(event) = watch.next_event() {
                    if sender.send(Message::Event(event)).is_err() {
                        return;
                    }
                }
            }
            thread::sleep(RETRY);
        }
    });
}

/// Follows every program's log, the kernel's among them, from what the
/// journal keeps.
fn follow_logs(sender: Sender<Message>) {
    thread::spawn(move || {
        loop {
            let follow =
                Client::connect(SOCKET).and_then(|client| client.follow_logs(None, KEPT as u32));
            if let Ok(mut logs) = follow {
                while let Ok(Some(entry)) = logs.next_entry() {
                    if sender.send(Message::Log(entry)).is_err() {
                        return;
                    }
                }
            }
            // A new follow sends what's kept again.
            thread::sleep(RETRY);
        }
    });
}

/// Reads keys, and the terminal's answers to the size question.
fn read_keys(sender: Sender<Message>) {
    thread::spawn(move || {
        let mut input = io::stdin();
        let mut bytes = [0; 64];
        loop {
            // A key that isn't a character arrives as one sequence in one
            // read.
            let read = match input.read(&mut bytes) {
                Ok(0) | Err(_) => return,
                Ok(read) => read,
            };
            for key in screen::keys(&bytes[..read]) {
                let message = match key {
                    screen::Key::Size(rows, columns) => Message::Size(rows, columns),
                    key => Message::Key(key),
                };
                if sender.send(message).is_err() {
                    return;
                }
            }
        }
    });
}
