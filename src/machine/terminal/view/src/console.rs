// SPDX-License-Identifier: MPL-2.0

//! The console: the node on one screen, in tabs. Node says what the node
//! is and how it's doing; Records browses the store; Logs follows every
//! program's lines, and Kernel the kernel's (the program `dmesg`). It's one
//! console wherever it runs: the node's own, on its terminal, and
//! `cli console`, over the API. Each brings its terminal, its line on
//! top and its keys, and feeds it the store's watch and the logs; cli
//! adds what changes the node, the node's own adds recovery.

use std::{collections::VecDeque, time::Instant};

use journal::{Entry, Stream};
use screen::{Key, Line, Style};
use store::Event;

use crate::{
    Browser, Level,
    focus::{self, Focus},
    mark, marked, node,
};

/// How many log lines, and kernel messages, the console keeps.
pub const KEPT: usize = 5000;
/// The program whose lines are the kernel's messages.
pub const KERNEL: &str = "dmesg";

/// A tab of the console: its own, or one a type's schema names
/// (`marked`), a table of the records of every type that names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tab {
    Node,
    Records,
    Logs,
    Kernel,
    /// One record in all its facets and everything connected to it.
    Focus,
    /// Where the tabs the schemas name go, in a console's list of tabs.
    Marked,
    /// A tab a schema names.
    Table(String),
}

impl Tab {
    fn name(&self) -> &str {
        match self {
            Self::Node => "Node",
            Self::Records => "Records",
            Self::Logs => "Logs",
            Self::Kernel => "Kernel",
            Self::Focus => "Focus",
            Self::Marked => "",
            Self::Table(name) => name,
        }
    }
}

/// What the console shows: the store, as the browser holds it, the logs,
/// and the tab in view.
pub struct Console {
    pub browser: Browser,
    pub tab: Tab,
    /// The tabs this console has, in order.
    tabs: Vec<Tab>,
    /// Every program's lines but the kernel's, oldest first.
    logs: VecDeque<Entry>,
    /// The kernel's messages, oldest first.
    kernel: VecDeque<Entry>,
    /// Lines up from the newest, on Logs and on Kernel; 0 follows the
    /// newest.
    scroll: [usize; 2],
    /// Lines down from the top of Hardware.
    top: usize,
    /// The program Logs shows, or every one.
    program: Option<String>,
    /// The record in focus, the trail to it and the places marked.
    pub focus: Focus,
}

/// The console moves and reads as its browser does.
impl std::ops::Deref for Console {
    type Target = Browser;

    fn deref(&self) -> &Browser {
        &self.browser
    }
}

impl std::ops::DerefMut for Console {
    fn deref_mut(&mut self) -> &mut Browser {
        &mut self.browser
    }
}

impl Console {
    /// A console with `tabs`, showing `tab`, its records at `level`.
    pub fn new(tabs: &[Tab], tab: Tab, level: Level) -> Self {
        Self {
            browser: Browser::new(level),
            tab,
            tabs: tabs.to_vec(),
            logs: VecDeque::new(),
            kernel: VecDeque::new(),
            scroll: [0; 2],
            top: 0,
            program: None,
            focus: Focus::default(),
        }
    }

    /// Takes in one event from the store's watch.
    pub fn apply(&mut self, event: Event, now: Instant) {
        self.browser.apply(event, now);
    }

    /// Takes in one log line: the kernel's to Kernel, the rest to Logs.
    pub fn log(&mut self, entry: Entry) {
        let (kept, at) = if entry.program == KERNEL {
            (&mut self.kernel, 1)
        } else {
            (&mut self.logs, 0)
        };
        if kept.len() == KEPT {
            kept.pop_front();
        }
        kept.push_back(entry);
        // A view scrolled back stays on the same lines.
        if self.scroll[at] > 0 {
            self.scroll[at] += 1;
        }
    }

    /// Takes in a key the console has a use for: one that picks a tab
    /// (its number, F1 on, or Tab for the next), or one that moves in the
    /// tab in view. Says whether it took it.
    pub fn press(&mut self, key: Key, half: usize) -> bool {
        // A search being typed takes every key.
        if self.tab == Tab::Records && self.browser.searching.is_some() {
            return self.browser.navigate(key, half);
        }
        // F focuses the record in view, on a tab of its own.
        if key == Key::Char('F')
            && self.tab == Tab::Records
            && self.tabs.contains(&Tab::Focus)
            && let Some((records, id)) = self.browser.focus()
        {
            let desired = store::Key::new(&records.namespace, &records.r#type, id);
            let key = crate::observed_key(&self.browser.rows, &desired)
                .filter(|k| {
                    !self.browser.rows.contains_key(&desired) && self.browser.rows.contains_key(k)
                })
                .unwrap_or(desired);
            self.focus.go(key);
            self.tab = Tab::Focus;
            return true;
        }
        let pick = match key {
            Key::Char(n @ '1'..='9') => Some(usize::from(n as u8 - b'1')),
            Key::Function(n @ 1..=9) => Some(usize::from(n - 1)),
            Key::Tab => {
                let tabs = self.tabs();
                tabs.iter()
                    .position(|tab| *tab == self.tab)
                    .map(|at| (at + 1) % tabs.len())
            }
            _ => None,
        };
        if let Some(at) = pick {
            if let Some(tab) = self.tabs().get(at) {
                self.tab = tab.clone();
            }
            return true;
        }
        match self.tab {
            Tab::Node | Tab::Marked => false,
            Tab::Table(_) => {
                match key {
                    Key::Up => self.top = self.top.saturating_sub(1),
                    Key::Down => self.top += 1,
                    Key::PageUp => self.top = self.top.saturating_sub(half.max(1) * 2),
                    Key::PageDown => self.top += half.max(1) * 2,
                    Key::Home => self.top = 0,
                    _ => return false,
                }
                true
            }
            Tab::Records => self.browser.navigate(key, half),
            Tab::Focus => self.press_focus(key),
            Tab::Logs => self.scrolled(0, key, half) || self.pick_program(key),
            Tab::Kernel => self.scrolled(1, key, half),
        }
    }

    /// Moves in Focus for `key`: ↑↓ pick a connected record, Enter
    /// focuses it, ←→ walk the trail, m marks a place, ' lists them.
    fn press_focus(&mut self, key: Key) -> bool {
        let (_, links) = focus::view(
            &self.focus,
            &self.browser.rows,
            &self.browser.conditions,
            80,
        );
        match key {
            Key::Up => self.focus.pick = self.focus.pick.saturating_sub(1),
            Key::Down => {
                self.focus.pick = (self.focus.pick + 1).min(links.len().saturating_sub(1));
            }
            Key::Enter => {
                if let Some(key) = links.get(self.focus.pick) {
                    self.focus.go(key.clone());
                }
            }
            Key::Left => {
                if self.focus.listing {
                    self.focus.listing = false;
                } else {
                    self.focus.back();
                }
            }
            Key::Right => {
                self.focus.forward();
            }
            Key::Char('m') => self.focus.mark(),
            Key::Char('\'') => {
                self.focus.listing = !self.focus.listing;
                self.focus.pick = 0;
            }
            _ => return false,
        }
        true
    }

    /// Scrolls Logs (`at` 0) or Kernel (1) for `key`, if it scrolls.
    fn scrolled(&mut self, at: usize, key: Key, half: usize) -> bool {
        let scroll = &mut self.scroll[at];
        match key {
            Key::Up => *scroll += 1,
            Key::Down => *scroll = scroll.saturating_sub(1),
            Key::PageUp => *scroll += half.max(1) * 2,
            Key::PageDown => *scroll = scroll.saturating_sub(half.max(1) * 2),
            Key::End => *scroll = 0,
            _ => return false,
        }
        true
    }

    /// Shows the next program's lines on Logs, or the last's, for `key`;
    /// past either end, every program's.
    fn pick_program(&mut self, key: Key) -> bool {
        let right = match key {
            Key::Right => true,
            Key::Left => false,
            _ => return false,
        };
        let mut programs: Vec<&str> = self
            .logs
            .iter()
            .map(|entry| entry.program.as_str())
            .collect();
        programs.sort_unstable();
        programs.dedup();
        let at = self
            .program
            .as_deref()
            .and_then(|program| programs.iter().position(|p| *p == program));
        let next = match (right, at) {
            (true, None) => programs.first().copied(),
            (true, Some(at)) => programs.get(at + 1).copied(),
            (false, None) => programs.last().copied(),
            (false, Some(0)) => None,
            (false, Some(at)) => programs.get(at - 1).copied(),
        };
        self.program = next.map(str::to_owned);
        self.scroll[0] = 0;
        true
    }

    /// Whether what's typed is text, a search, so a key is the host's
    /// only if the console doesn't take it.
    pub fn typing(&self) -> bool {
        match self.tab {
            Tab::Records => self.browser.searching.is_some(),
            _ => false,
        }
    }

    /// The tabs, in order: the console's own, and in `Marked`'s place
    /// each one the schemas name.
    pub fn tabs(&self) -> Vec<Tab> {
        self.tabs
            .iter()
            .flat_map(|tab| match tab {
                Tab::Marked => marked::tabs(&self.browser.rows)
                    .into_iter()
                    .map(Tab::Table)
                    .collect(),
                tab => vec![tab.clone()],
            })
            .collect()
    }

    /// How wide the tabs are at the foot, before its keys.
    pub fn tabs_width(&self) -> usize {
        let tabs = self.tabs();
        match tabs.len() {
            0 | 1 => 0,
            _ => {
                tabs.iter()
                    .map(|tab| tab.name().chars().count() + 5)
                    .sum::<usize>()
                    + 1
            }
        }
    }

    /// The keys that do something in the tab in view, for the foot.
    pub fn moves(&self) -> Vec<String> {
        match self.tab {
            Tab::Node | Tab::Marked => Vec::new(),
            Tab::Focus => vec![
                "↑↓ pick".to_owned(),
                "Enter focus".to_owned(),
                "←→ back, forward".to_owned(),
                "m mark".to_owned(),
                "' places".to_owned(),
            ],
            Tab::Table(_) => {
                vec!["↑↓ scroll".to_owned(), "Home top".to_owned()]
            }
            Tab::Records => self
                .browser
                .moves()
                .into_iter()
                .map(str::to_owned)
                .chain(
                    (self.tabs.contains(&Tab::Focus) && self.browser.focus().is_some())
                        .then(|| "F focus".to_owned()),
                )
                .collect(),
            Tab::Logs => vec![
                "↑↓ scroll".to_owned(),
                format!("←→ {}", self.program.as_deref().unwrap_or("every program")),
                "End newest".to_owned(),
            ],
            Tab::Kernel => vec!["↑↓ scroll".to_owned(), "End newest".to_owned()],
        }
    }

    /// Everything the console holds of the node, as a capture
    /// (a text capture for clients to read):
    /// every record, the conditions, each program's lines and the
    /// kernel's, each message by how long before the newest it came.
    pub fn capture(&self) -> String {
        let mut out = String::new();
        let mut section = |head: String, body: &str| {
            out.push_str(&format!("=== {head}\n"));
            for line in body.trim_end_matches('\n').lines() {
                // A body's own line that would read as a section is escaped.
                if line.starts_with("=== ") || line.starts_with('\\') {
                    out.push('\\');
                }
                out.push_str(line);
                out.push('\n');
            }
        };
        for (key, row) in &self.browser.rows {
            section(
                format!("record {}/{}/{}", key.namespace, key.r#type, key.id),
                &String::from_utf8_lossy(&row.record.spec),
            );
        }
        let conditions: Vec<String> = self
            .browser
            .conditions
            .values()
            .map(|(c, _)| match c.status {
                true => format!("{}/{}: true", c.namespace, c.name),
                false => format!("{}/{}: false ({})", c.namespace, c.name, c.reason),
            })
            .collect();
        section("conditions".to_owned(), &conditions.join("\n"));
        let mut programs: Vec<&str> = self.logs.iter().map(|e| e.program.as_str()).collect();
        programs.sort_unstable();
        programs.dedup();
        for program in programs {
            let lines: Vec<&str> = self
                .logs
                .iter()
                .filter(|e| e.program == program)
                .map(|e| e.text.as_str())
                .collect();
            section(format!("logs {program}"), &lines.join("\n"));
        }
        let newest = self.kernel.back().map(|e| e.time).unwrap_or_default();
        for entry in self.kernel.iter().rev() {
            section(
                format!("kernel {}", newest.saturating_sub(entry.time).as_secs()),
                &entry.text,
            );
        }
        out
    }

    /// The node's name and whether it's ready, for a console with no line
    /// of its own on top.
    pub fn title(&self) -> Line {
        node::title(&self.browser.rows, &self.browser.conditions)
    }

    /// The frame for a window `columns` wide and `rows` high, at `now`:
    /// `top` above, then the tab in view, then a foot: the tabs on the
    /// left, `keys` on the right.
    pub fn lines(
        &self,
        columns: usize,
        rows: usize,
        now: Instant,
        top: Line,
        keys: Line,
    ) -> Vec<Line> {
        let mut foot = Line::default();
        let tabs = self.tabs();
        if tabs.len() > 1 {
            for (n, tab) in tabs.iter().enumerate() {
                let style = if *tab == self.tab {
                    Style::Selected
                } else {
                    Style::Dim
                };
                foot.push(style, &format!(" {} {} ", n + 1, tab.name()));
                foot.push(Style::Plain, " ");
            }
        }
        let used = foot.text().chars().count() + keys.text().chars().count();
        // A column spare at the right: a terminal that draws a box
        // character wide, or wraps at the last column, keeps every key.
        foot.push(
            Style::Plain,
            &" ".repeat(columns.saturating_sub(used + 1).max(2)),
        );
        foot.extend(keys);
        if self.tab == Tab::Records {
            let mut frame = self.browser.frame(columns, rows, now, top, foot);
            let end = frame.len().saturating_sub(2);
            if end > 2 {
                mark::watermark(&mut frame[2..end], columns, &mark::mark());
            }
            return frame;
        }
        // The top line, a rule, the tab, a rule and the foot.
        let body = rows.saturating_sub(4);
        let rule = Line::of(Style::Dim, &"─".repeat(columns));
        let mut lines = match &self.tab {
            Tab::Node | Tab::Marked => {
                node::lines(&self.browser.rows, &self.browser.conditions, columns)
            }
            Tab::Focus => {
                focus::view(
                    &self.focus,
                    &self.browser.rows,
                    &self.browser.conditions,
                    columns,
                )
                .0
            }
            Tab::Table(name) => {
                let lines = marked::table(&self.browser.rows, name);
                // Never past the last screenful.
                let top = self.top.min(lines.len().saturating_sub(body));
                lines.into_iter().skip(top).collect()
            }
            Tab::Logs => self.log_lines(body),
            Tab::Kernel => self.kernel_lines(body),
            Tab::Records => unreachable!("drawn above"),
        };
        lines.truncate(body);
        lines.resize(body, Line::default());
        mark::watermark(&mut lines, columns, &mark::mark());
        let mut frame = vec![top, rule.clone()];
        frame.extend(lines);
        frame.push(rule);
        frame.push(foot);
        frame
    }

    fn log_lines(&self, rows: usize) -> Vec<Line> {
        let shown: Vec<&Entry> = self
            .logs
            .iter()
            .filter(|entry| self.program.as_deref().is_none_or(|p| entry.program == p))
            .collect();
        window(&shown, rows, self.scroll[0])
            .iter()
            .map(|entry| {
                let mut line = Line::default();
                line.push(Style::Dim, &format!("{:>9} ", seconds(entry)));
                line.push(Style::Accent, &format!("{:<9} ", entry.program));
                // Programs begin their lines with their own name; the
                // column has it already.
                let text = entry
                    .text
                    .strip_prefix(&format!("{}: ", entry.program))
                    .unwrap_or(&entry.text);
                line.push(style(entry), text);
                line
            })
            .collect()
    }

    fn kernel_lines(&self, rows: usize) -> Vec<Line> {
        let shown: Vec<&Entry> = self.kernel.iter().collect();
        window(&shown, rows, self.scroll[1])
            .iter()
            .map(|entry| {
                let mut line = Line::default();
                line.push(Style::Dim, &format!("{:>9} ", seconds(entry)));
                line.push(style(entry), &entry.text);
                line
            })
            .collect()
    }
}

/// How a log line looks: what went to stderr, the kernel's errors among
/// them, stands out.
fn style(entry: &Entry) -> Style {
    match entry.stream {
        Stream::Err => Style::Bad,
        Stream::Out => Style::Plain,
    }
}

/// The `rows` items ending `scroll` up from the newest.
fn window<'a, T>(items: &[&'a T], rows: usize, scroll: usize) -> Vec<&'a T> {
    let end = items.len().saturating_sub(scroll);
    let start = end.saturating_sub(rows);
    items[start..end].to_vec()
}

/// When a line was written, in seconds since boot with three decimals.
fn seconds(entry: &Entry) -> String {
    let micros = entry.time.as_micros();
    format!("{}.{:03}", micros / 1_000_000, micros / 1000 % 1000)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn entry(program: &str, micros: u64, stream: Stream, text: &str) -> Entry {
        Entry {
            program: program.to_owned(),
            time: Duration::from_micros(micros),
            stream,
            facility: None,
            text: text.to_owned(),
        }
    }

    fn texts(console: &Console) -> Vec<String> {
        console
            .lines(60, 10, Instant::now(), Line::new("top"), Line::new("keys"))
            .iter()
            .map(|line| line.text().trim_end().to_owned())
            .collect()
    }

    #[test]
    fn the_kernel_has_its_own_tab_and_logs_pick_a_program() {
        let tabs = [Tab::Node, Tab::Records, Tab::Logs, Tab::Kernel];
        let mut console = Console::new(&tabs, Tab::Logs, Level::Store);
        console.log(entry("api", 1_500_000, Stream::Out, "api: listening"));
        console.log(entry("dmesg", 2_000_000, Stream::Err, "oops"));
        console.log(entry("time", 3_000_000, Stream::Out, "synchronized"));
        let shown = texts(&console);
        assert!(
            shown.contains(&"    1.500 api       listening".to_owned()),
            "{shown:?}"
        );
        assert!(!shown.iter().any(|line| line.contains("oops")), "{shown:?}");
        // → shows the first program alone.
        assert!(console.press(Key::Right, 2));
        assert!(
            !texts(&console)
                .iter()
                .any(|line| line.contains("synchronized"))
        );
        // 4 is Kernel, with its line marked as an error.
        assert!(console.press(Key::Char('4'), 2));
        assert_eq!(console.tab, Tab::Kernel);
        let line = console
            .lines(60, 10, Instant::now(), Line::new("top"), Line::new("keys"))
            .remove(2);
        assert_eq!(line.text().trim_end(), "    2.000 oops");
        assert!(line.text().contains("oops"));
    }

    #[test]
    fn a_capture_holds_what_the_console_does() {
        let mut console = Console::new(&[Tab::Node], Tab::Node, Level::Store);
        console.apply(
            Event::Snapshot(vec![store::Record {
                key: store::Key::new("network", "network.Link.v1.state", "eth0"),
                version: 1,
                spec: b"carrier=1\n=== odd\n".to_vec(),
                phase: store::Phase::Active,
                finalizers: Vec::new(),
            }]),
            Instant::now(),
        );
        console.log(entry("network", 1_000_000, Stream::Out, "eth0 up"));
        console.log(entry("dmesg", 1_000_000, Stream::Err, "NETDEV WATCHDOG"));
        console.log(entry("dmesg", 5_000_000, Stream::Out, "later"));
        let text = console.capture();
        assert!(
            text.contains("=== record network/network.Link.v1.state/eth0\ncarrier=1\n\\=== odd\n")
        );
        assert!(text.contains("=== logs network\neth0 up\n"));
        assert!(text.contains("=== kernel 4\nNETDEV WATCHDOG\n"));
        assert!(text.contains("=== kernel 0\nlater\n"));
    }

    #[test]
    fn the_foot_names_the_tabs_and_tab_goes_round() {
        let mut console = Console::new(&[Tab::Node, Tab::Logs], Tab::Node, Level::Store);
        let foot = texts(&console).pop().unwrap();
        // The tabs on the left, the keys on the right.
        assert!(foot.starts_with(" 1 Node   2 Logs  "));
        assert!(foot.ends_with("   keys") && foot.chars().count() == 59);
        assert!(console.press(Key::Tab, 2) && console.tab == Tab::Logs);
        assert!(console.press(Key::Tab, 2) && console.tab == Tab::Node);
        // A tab it hasn't isn't picked.
        assert!(console.press(Key::Char('3'), 2) && console.tab == Tab::Node);
    }
}
