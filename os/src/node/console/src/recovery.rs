// SPDX-License-Identifier: MPL-2.0

//! Break-glass recovery at the console: R asks for the recovery phrase;
//! the right one, which the node's TPM checks, opens the node's config to
//! edit and apply through the config intake and its rules, as any client
//! applies it, so the result is still checked. Nothing else: no shell, no
//! files, no keys. The phrase is used up: the new one is never shown here,
//! where anyone near the console could see it; an admin fetches it once
//! with ouro. Ctrl-Q leaves.

use store::{Collection, SOCKET, client::Client};
use wizard::{Asked, Wizard};

use screen::{Key, Line, Style};

/// Where recovery is.
pub enum Recovery {
    Off,
    /// Typing the phrase, and why the last one failed.
    Phrase {
        typed: String,
        failed: Option<String>,
    },
    /// Recovery is open: the config, being edited.
    Open(Editor),
}

pub struct Editor {
    lines: Vec<String>,
    row: usize,
    column: usize,
    /// What the last apply said.
    status: Option<(Style, String)>,
    /// The guided fix, when an apply broke a rule another document would
    /// keep: ouro's, the same steps.
    wizard: Option<Wizard>,
    /// The text as last read or applied, to tell unapplied edits.
    applied: Vec<String>,
    /// Ctrl-Q was pressed with unapplied edits: a second one leaves.
    leaving: bool,
}

impl Recovery {
    pub fn is_on(&self) -> bool {
        !matches!(self, Recovery::Off)
    }

    pub fn start(&mut self) {
        *self = Recovery::Phrase {
            typed: String::new(),
            failed: None,
        };
    }

    pub fn press(&mut self, key: Key) {
        if key == Key::Ctrl('q') {
            if let Recovery::Open(editor) = self
                && editor.edited()
                && !editor.leaving
            {
                editor.leaving = true;
                editor.status = Some((
                    Style::Warn,
                    "the edit isn't applied: Ctrl-S applies it, Ctrl-Q again leaves without it"
                        .to_owned(),
                ));
                return;
            }
            *self = Recovery::Off;
            return;
        }
        if let Recovery::Open(editor) = self {
            editor.leaving = false;
        }
        match self {
            Recovery::Off => {}
            Recovery::Phrase { typed, failed } => match key {
                Key::Char(c) if c.is_ascii_alphanumeric() || c == '-' || c == ' ' => typed.push(c),
                Key::Backspace => drop(typed.pop()),
                Key::Enter => match connect()
                    .and_then(|mut store| store.recover(typed).map_err(|err| err.to_string()))
                {
                    Ok(()) => *self = Recovery::Open(Editor::new()),
                    Err(err) => {
                        *failed = Some(err);
                        typed.clear();
                    }
                },
                _ => {}
            },
            Recovery::Open(editor) => editor.press(key),
        }
    }

    pub fn lines(&self, rows: usize) -> Vec<Line> {
        let mut lines = vec![Line::of(Style::Warn, " Break-glass recovery")];
        lines.push(Line::default());
        match self {
            Recovery::Off => {}
            Recovery::Phrase { typed, failed } => {
                lines.push(Line::of(
                    Style::Plain,
                    " Type the recovery phrase you wrote down, then Enter. Ctrl-Q leaves.",
                ));
                lines.push(Line::of(
                    Style::Dim,
                    " Wrong phrases count toward the TPM's lockout. Using it is recorded, and attestation shows it.",
                ));
                lines.push(Line::default());
                let mut prompt = Line::of(Style::Plain, " Phrase: ");
                prompt.push(Style::Bold, &"•".repeat(typed.chars().count()));
                prompt.push(Style::Selected, " ");
                lines.push(prompt);
                if let Some(failed) = failed {
                    lines.push(Line::default());
                    lines.push(Line::of(Style::Bad, &format!(" {failed}")));
                }
            }
            Recovery::Open(editor) => lines.extend(editor.lines(rows.saturating_sub(2))),
        }
        lines
    }

    /// The keys the foot of the screen names, for where recovery is.
    pub fn keys(&self) -> &'static str {
        match self {
            Recovery::Off => "",
            Recovery::Phrase { .. } => "Recovery: Enter checks the phrase · Ctrl-Q leaves",
            Recovery::Open(editor) if editor.wizard.is_some() => {
                "Recovery: the guided fix · Ctrl-Q leaves recovery"
            }
            Recovery::Open(editor) if editor.edited() => {
                "Recovery: not applied yet · Ctrl-S applies · Ctrl-Q leaves"
            }
            Recovery::Open(_) => "Recovery: Ctrl-S applies · Ctrl-Q leaves",
        }
    }
}

impl Editor {
    fn new() -> Self {
        let (lines, status) = match connect()
            .and_then(|mut store| store.config(None).map_err(|err| err.to_string()))
        {
            Ok(text) => (
                text.lines().map(str::to_owned).collect(),
                Some((Style::Dim, "the node's config, as it's applied".to_owned())),
            ),
            Err(err) => (
                Vec::new(),
                Some((Style::Bad, format!("reading the config: {err}"))),
            ),
        };
        let lines = if lines.is_empty() {
            vec![String::new()]
        } else {
            lines
        };
        Self {
            applied: lines.clone(),
            lines,
            row: 0,
            column: 0,
            status,
            wizard: None,
            leaving: false,
        }
    }

    /// Whether the text differs from what was last read or applied.
    fn edited(&self) -> bool {
        self.lines != self.applied
    }

    fn press(&mut self, key: Key) {
        if let Some(wizard) = &mut self.wizard {
            match wizard.press(key) {
                Asked::Apply => {
                    let documents = wizard.documents();
                    self.wizard = None;
                    self.apply_text(&documents, true);
                }
                Asked::Cancel => {
                    self.wizard = None;
                    self.status = Some((
                        Style::Dim,
                        "left the guided fix; the edit is as it was".to_owned(),
                    ));
                }
                Asked::Full => {
                    self.status = Some((
                        Style::Dim,
                        "edit the whole document from the editor: leave the fix with q".to_owned(),
                    ));
                }
                Asked::None => {}
            }
            return;
        }
        let line_len = |editor: &Self| editor.lines[editor.row].chars().count();
        match key {
            Key::Ctrl('s') => self.apply(),
            Key::Up => self.row = self.row.saturating_sub(1),
            Key::Down => self.row = (self.row + 1).min(self.lines.len() - 1),
            Key::Left => self.column = self.column.saturating_sub(1),
            Key::Right => self.column += 1,
            Key::PageUp => self.row = self.row.saturating_sub(10),
            Key::PageDown => self.row = (self.row + 10).min(self.lines.len() - 1),
            Key::End => self.column = line_len(self),
            Key::Char(c) => {
                let at = self.at();
                self.lines[self.row].insert(at, c);
                self.column = self.column.min(line_len(self) - 1) + 1;
            }
            Key::Backspace => {
                if self.column > 0 {
                    let line = &mut self.lines[self.row];
                    if let Some((byte, _)) = line.char_indices().nth(self.column - 1) {
                        line.remove(byte);
                    }
                    self.column -= 1;
                } else if self.row > 0 {
                    let line = self.lines.remove(self.row);
                    self.row -= 1;
                    self.column = line_len(self);
                    self.lines[self.row].push_str(&line);
                }
            }
            Key::Enter => {
                let at = self.at();
                let rest = self.lines[self.row].split_off(at);
                self.lines.insert(self.row + 1, rest);
                self.row += 1;
                self.column = 0;
            }
            _ => {}
        }
        self.column = self.column.min(line_len(self));
    }

    /// The cursor's byte offset in its line.
    fn at(&self) -> usize {
        let line = &self.lines[self.row];
        line.char_indices()
            .nth(self.column)
            .map_or(line.len(), |(byte, _)| byte)
    }

    /// Applies the config as edited, through the intake: every owner
    /// judges it, its rules included, as from any client.
    fn apply(&mut self) {
        let text = self.lines.join("\n") + "\n";
        self.apply_text(&text, false);
    }

    /// Applies `text`. Refused for a rule another document would keep, it
    /// offers the guided fix, unless this was the fix's own apply.
    fn apply_text(&mut self, text: &str, fixing: bool) {
        let applied =
            connect().and_then(|mut store| store.apply(text).map_err(|err| err.to_string()));
        if let Ok((false, verdicts)) = &applied
            && !fixing
        {
            let rejections: Vec<String> = verdicts
                .iter()
                .filter_map(|verdict| verdict.rejection.clone())
                .collect();
            let steps = connect().map(|mut store| {
                // What the node has now, so a step starts from it: turning
                // DHCP off starts from the lease's address and route.
                let catalog: Vec<_> = store
                    .types(None)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(collection, ..)| collection)
                    .filter(|collection| collection.r#type.ends_with(".schema"))
                    .collect();
                let mut read = |namespace: &str, r#type: &str| {
                    store
                        .list(&Collection::new(namespace, r#type))
                        .unwrap_or_default()
                        .into_iter()
                        .map(|r| (r.key.id, String::from_utf8_lossy(&r.spec).into_owned()))
                        .collect()
                };
                wizard::rule_steps(&rejections, text, &catalog, &mut read)
            });
            if let Ok(steps) = steps
                && !steps.is_empty()
            {
                self.wizard = Some(Wizard::new(
                    text.to_owned(),
                    String::new(),
                    Vec::new(),
                    steps,
                ));
                self.status = Some((Style::Warn, format!("refused: {}", rejections.join("; "))));
                return;
            }
        }
        self.status = Some(match applied {
            Ok((true, _)) => (Style::Good, "applied: every owner accepted it".to_owned()),
            Ok((false, verdicts)) => {
                let why = verdicts
                    .iter()
                    .find_map(|verdict| verdict.rejection.clone())
                    .unwrap_or_else(|| "not accepted".to_owned());
                (Style::Bad, format!("refused: {why}"))
            }
            Err(err) => (Style::Bad, format!("applying: {err}")),
        });
        if !fixing && matches!(self.status, Some((Style::Good, _))) {
            self.applied = self.lines.clone();
        }
        if fixing && matches!(self.status, Some((Style::Good, _))) {
            // What was applied is now the config: show it.
            if let Ok(text) =
                connect().and_then(|mut store| store.config(None).map_err(|err| err.to_string()))
            {
                self.lines = text.lines().map(str::to_owned).collect();
                self.applied = self.lines.clone();
                self.row = 0;
                self.column = 0;
            }
        }
    }

    fn lines(&self, rows: usize) -> Vec<Line> {
        let mut lines = Vec::new();
        if let Some(wizard) = &self.wizard {
            if let Some((style, status)) = &self.status {
                lines.push(Line::of(*style, &format!(" {status}")));
                lines.push(Line::default());
            }
            let room = rows.saturating_sub(lines.len());
            // The wizard's lines, a space in, as the rest of the screen.
            for line in wizard.render(100, room) {
                let mut indented = Line::of(Style::Plain, " ");
                indented.push(
                    if line.is_lit() {
                        Style::Selected
                    } else {
                        Style::Plain
                    },
                    &line.text(),
                );
                lines.push(indented);
            }
            return lines;
        }
        lines.push(Line::of(
            Style::Warn,
            concat!(
                " The phrase is used up. A new one is ready: an admin fetches it once with ",
                env!("CLI"),
                "."
            ),
        ));
        lines.push(Line::of(
            Style::Dim,
            " Edit the config. Applying it checks it against every owner's rules.",
        ));
        if let Some((style, status)) = &self.status {
            lines.push(Line::of(*style, &format!(" {status}")));
        }
        lines.push(Line::default());

        let room = rows.saturating_sub(lines.len()).max(1);
        // From the top, until the cursor would be past the foot.
        let top = (self.row + 1).saturating_sub(room);
        for (n, text) in self.lines.iter().enumerate().skip(top).take(room) {
            let mut line = Line::of(Style::Dim, &format!("{:>4} ", n + 1));
            if n == self.row {
                let before: String = text.chars().take(self.column).collect();
                let under: String = text
                    .chars()
                    .nth(self.column)
                    .map_or(" ".to_owned(), String::from);
                let after: String = text.chars().skip(self.column + 1).collect();
                line.push(Style::Plain, &before);
                line.push(Style::Selected, &under);
                line.push(Style::Plain, &after);
            } else {
                line.push(Style::Plain, text);
            }
            lines.push(line);
        }
        lines
    }
}

fn connect() -> Result<Client, String> {
    Client::connect(SOCKET).map_err(|err| format!("reaching the store: {err}"))
}
